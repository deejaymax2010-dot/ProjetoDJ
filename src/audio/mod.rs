pub mod deck;
pub mod decode;
pub mod devices;
pub mod dsp;
pub mod formant;
pub mod fx;
pub mod minimix;
pub mod sampler;

use crate::audio::deck::{AudioFrame, DeckHandle, DeckId, DeckShared};
use crate::audio::devices::{
    ActiveAudioStatus, AudioDeviceInfo, AudioInputDeviceInfo, enumerate_audio_devices_safe,
    enumerate_input_devices_safe, open_duplex_stream,
};
use crate::audio::dsp::{LiveLufsMeter, ThreeBandEq, equal_power_crossfade, soft_limit};
use crate::audio::fx::AutoDucker;
use crate::audio::minimix::{
    DeckFxProcessor, DeckFxShared, LiveInputFrame, MiniMixConfig, MiniMixHandle, MiniMixSlot,
};
use crate::audio::sampler::{SamplerConfig, SamplerHandle, SamplerSlot};
use crate::config::{AudioConfig, ChannelRouting};
use cpal::Stream;
use rtrb::{Consumer, RingBuffer};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

pub struct MixerShared {
    pub crossfader_bits: AtomicU32,
    pub master_vol_bits: AtomicU32,
    pub cue_vol_bits: AtomicU32,
    pub master_peak_l_bits: AtomicU32,
    pub master_peak_r_bits: AtomicU32,
    pub master_lufs_momentary_bits: AtomicU32,
    pub master_lufs_short_bits: AtomicU32,
    pub routing_mode: AtomicU8,
    pub master_ch_l: AtomicU8,
    pub master_ch_r: AtomicU8,
    pub cue_ch_l: AtomicU8,
    pub cue_ch_r: AtomicU8,
}

impl MixerShared {
    pub fn new(routing: &ChannelRouting) -> Self {
        let s = Self {
            crossfader_bits: AtomicU32::new(0.0_f32.to_bits()),
            master_vol_bits: AtomicU32::new(0.95_f32.to_bits()),
            cue_vol_bits: AtomicU32::new(0.85_f32.to_bits()),
            master_peak_l_bits: AtomicU32::new(0.0_f32.to_bits()),
            master_peak_r_bits: AtomicU32::new(0.0_f32.to_bits()),
            master_lufs_momentary_bits: AtomicU32::new((-60.0_f32).to_bits()),
            master_lufs_short_bits: AtomicU32::new((-60.0_f32).to_bits()),
            routing_mode: AtomicU8::new(0),
            master_ch_l: AtomicU8::new(0),
            master_ch_r: AtomicU8::new(1),
            cue_ch_l: AtomicU8::new(2),
            cue_ch_r: AtomicU8::new(3),
        };
        s.apply_routing(routing);
        s
    }

    pub fn apply_routing(&self, routing: &ChannelRouting) {
        match routing {
            ChannelRouting::StereoMaster { left, right } => {
                self.routing_mode.store(0, Ordering::Relaxed);
                self.master_ch_l.store((*left).min(255) as u8, Ordering::Relaxed);
                self.master_ch_r.store((*right).min(255) as u8, Ordering::Relaxed);
            }
            ChannelRouting::MultiChannel {
                master_pair,
                cue_pair,
            } => {
                self.routing_mode.store(1, Ordering::Relaxed);
                self.master_ch_l
                    .store(master_pair.0.min(255) as u8, Ordering::Relaxed);
                self.master_ch_r
                    .store(master_pair.1.min(255) as u8, Ordering::Relaxed);
                self.cue_ch_l
                    .store(cue_pair.0.min(255) as u8, Ordering::Relaxed);
                self.cue_ch_r
                    .store(cue_pair.1.min(255) as u8, Ordering::Relaxed);
            }
            ChannelRouting::SplitMono { master_ch, cue_ch } => {
                self.routing_mode.store(2, Ordering::Relaxed);
                self.master_ch_l
                    .store((*master_ch).min(255) as u8, Ordering::Relaxed);
                self.cue_ch_l
                    .store((*cue_ch).min(255) as u8, Ordering::Relaxed);
            }
        }
    }

    #[inline]
    pub fn crossfader(&self) -> f32 {
        f32::from_bits(self.crossfader_bits.load(Ordering::Relaxed)).clamp(-1.0, 1.0)
    }

    #[inline]
    pub fn set_crossfader(&self, pos: f32) {
        self.crossfader_bits
            .store(pos.clamp(-1.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn master_vol(&self) -> f32 {
        f32::from_bits(self.master_vol_bits.load(Ordering::Relaxed)).clamp(0.0, 1.5)
    }

    #[inline]
    pub fn set_master_vol(&self, vol: f32) {
        self.master_vol_bits
            .store(vol.clamp(0.0, 1.5).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn cue_vol(&self) -> f32 {
        f32::from_bits(self.cue_vol_bits.load(Ordering::Relaxed)).clamp(0.0, 1.5)
    }

    #[inline]
    pub fn set_cue_vol(&self, vol: f32) {
        self.cue_vol_bits
            .store(vol.clamp(0.0, 1.5).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn master_peaks(&self) -> (f32, f32) {
        (
            f32::from_bits(self.master_peak_l_bits.load(Ordering::Relaxed)),
            f32::from_bits(self.master_peak_r_bits.load(Ordering::Relaxed)),
        )
    }

    #[inline]
    pub fn master_lufs(&self) -> (f32, f32) {
        (
            f32::from_bits(self.master_lufs_momentary_bits.load(Ordering::Relaxed)),
            f32::from_bits(self.master_lufs_short_bits.load(Ordering::Relaxed)),
        )
    }
}

#[derive(Clone, Copy)]
struct BlockParams {
    current_epoch: u64,
    is_playing: bool,
    channel_vol: f32,
    lufs_gain: f32,
    pfl: bool,
}

struct DeckAudioSlot {
    shared: Arc<DeckShared>,
    cons: Consumer<AudioFrame>,
    eq: ThreeBandEq,
    last_epoch: u64,
    ramp: f32,
    peak_l: f32,
    peak_r: f32,
}

impl DeckAudioSlot {
    fn new(shared: Arc<DeckShared>, cons: Consumer<AudioFrame>, sample_rate: u32) -> Self {
        let last_epoch = shared.epoch.load(Ordering::Acquire);
        Self {
            shared,
            cons,
            eq: ThreeBandEq::new(sample_rate),
            last_epoch,
            ramp: 0.0,
            peak_l: 0.0,
            peak_r: 0.0,
        }
    }

    #[inline]
    fn drain_stale_epochs(&mut self, current_epoch: u64) {
        for _ in 0..16_384 {
            let Ok(front) = self.cons.peek() else {
                break;
            };
            if front.epoch == current_epoch {
                break;
            }
            let _ = self.cons.pop();
        }
    }

    #[inline]
    fn prepare_block(&mut self, sample_rate: u32) -> BlockParams {
        self.eq.set_sample_rate(sample_rate);
        let (low, mid, high) = self.shared.eq_gains();
        self.eq.set_gains(low, mid, high);

        let current_epoch = self.shared.epoch.load(Ordering::Acquire);
        let is_playing = self.shared.playing.load(Ordering::Acquire);
        if current_epoch != self.last_epoch {
            self.last_epoch = current_epoch;
            self.ramp = 0.0;
        }
        self.drain_stale_epochs(current_epoch);

        BlockParams {
            current_epoch,
            is_playing,
            channel_vol: self.shared.volume(),
            lufs_gain: self.shared.lufs_gain(),
            pfl: self.shared.pfl_cue.load(Ordering::Relaxed),
        }
    }

    #[inline]
    fn next_processed_frame(&mut self, params: &BlockParams, peak_decay: f32) -> (f32, f32, f32, f32) {
        let mut raw_l = 0.0f32;
        let mut raw_r = 0.0f32;

        if (params.is_playing || self.ramp > 0.0)
            && let Ok(frame) = self.cons.pop()
            && frame.epoch == params.current_epoch
        {
            raw_l = frame.left;
            raw_r = frame.right;
            if params.is_playing {
                self.shared
                    .position_frames
                    .store(frame.source_frame, Ordering::Relaxed);
            }
        }

        let target_ramp = if params.is_playing { 1.0 } else { 0.0 };
        let step = 1.0 / 128.0;
        if self.ramp < target_ramp {
            self.ramp = (self.ramp + step).min(1.0);
        } else if self.ramp > target_ramp {
            self.ramp = (self.ramp - step).max(0.0);
        }

        let (el, er) = self.eq.process_frame(raw_l, raw_r);
        let pre_fader = params.lufs_gain * self.ramp;
        let pfl_l = el * pre_fader;
        let pfl_r = er * pre_fader;
        let out_l = pfl_l * params.channel_vol;
        let out_r = pfl_r * params.channel_vol;

        self.peak_l = (self.peak_l * peak_decay).max(out_l.abs().min(1.2));
        self.peak_r = (self.peak_r * peak_decay).max(out_r.abs().min(1.2));
        if self.peak_l < 1e-6 {
            self.peak_l = 0.0;
        }
        if self.peak_r < 1e-6 {
            self.peak_r = 0.0;
        }

        (out_l, out_r, pfl_l, pfl_r)
    }

    #[inline]
    fn flush_peaks(&self) {
        self.shared
            .peak_l_bits
            .store(self.peak_l.to_bits(), Ordering::Relaxed);
        self.shared
            .peak_r_bits
            .store(self.peak_r.to_bits(), Ordering::Relaxed);
    }
}

const LIVE_INPUT_RING_CAP: usize = 8_192;

struct CallbackState {
    deck_a: DeckAudioSlot,
    deck_b: DeckAudioSlot,
    deck_a_fx_shared: Arc<DeckFxShared>,
    deck_b_fx_shared: Arc<DeckFxShared>,
    deck_a_fx: DeckFxProcessor,
    deck_b_fx: DeckFxProcessor,
    sampler: SamplerSlot,
    sampler_shared: Arc<SamplerShared>,
    minimix: MiniMixSlot,
    minimix_grouped: Arc<AtomicBool>,
    input_cons: Option<Consumer<LiveInputFrame>>,
    ducker: AutoDucker,
    live_bpm_bits: Arc<AtomicU32>,
    mixer: Arc<MixerShared>,
    lufs_meter: LiveLufsMeter,
    master_peak_l: f32,
    master_peak_r: f32,
}

use crate::audio::sampler::SamplerShared;

impl CallbackState {
    fn render(&mut self, output: &mut [f32], channels: usize, sample_rate: u32) {
        if channels == 0 {
            return;
        }
        let sr = sample_rate.max(32_000);
        self.lufs_meter.set_sample_rate(sr);
        self.ducker.set_sample_rate(sr);
        self.deck_a_fx.set_sample_rate(sr);
        self.deck_b_fx.set_sample_rate(sr);
        let peak_decay = (-1.0_f32 / (0.16_f32 * sr as f32)).exp();

        let crossfader = self.mixer.crossfader();
        let (gain_a, gain_b) = equal_power_crossfade(crossfader);
        let master_vol = self.mixer.master_vol();
        let cue_vol = self.mixer.cue_vol();
        let live_bpm = f32::from_bits(self.live_bpm_bits.load(Ordering::Relaxed)).clamp(40.0, 240.0);
        let grouped = self.minimix_grouped.load(Ordering::Relaxed);

        let routing_mode = self.mixer.routing_mode.load(Ordering::Relaxed);
        let m_l_ch = (self.mixer.master_ch_l.load(Ordering::Relaxed) as usize).min(channels - 1);
        let m_r_ch = (self.mixer.master_ch_r.load(Ordering::Relaxed) as usize).min(channels - 1);
        let c_l_ch = (self.mixer.cue_ch_l.load(Ordering::Relaxed) as usize).min(channels - 1);
        let c_r_ch = (self.mixer.cue_ch_r.load(Ordering::Relaxed) as usize).min(channels - 1);

        let params_a = self.deck_a.prepare_block(sr);
        let params_b = self.deck_b.prepare_block(sr);
        self.sampler.prepare_block();
        self.minimix.prepare_block(sr);

        // Evita acúmulo de latência se o clock da entrada ficar adiantado ao longo de horas
        if let Some(cons) = &mut self.input_cons {
            while cons.slots() > 1024 {
                if cons.pop().is_err() {
                    break;
                }
            }
        }

        let sp_duck_db = self.sampler_shared.duck_db();

        for frame in output.chunks_exact_mut(channels) {
            let in_frame = self
                .input_cons
                .as_mut()
                .and_then(|c| c.pop().ok())
                .unwrap_or_default();

            let (mm_l, mm_r, mm_pfl_l, mm_pfl_r, mm_duck, mm_atten_db, mm_rel_ms) =
                self.minimix.process_frame(&in_frame, live_bpm, peak_decay, grouped);
            let (sp_l, sp_r, sp_pfl_l, sp_pfl_r, sp_duck) = self.sampler.next_frame(sr, peak_decay);

            let eff_duck_trig = mm_duck || sp_duck;
            let eff_atten = if mm_duck && sp_duck {
                mm_atten_db.max(sp_duck_db)
            } else if mm_duck {
                mm_atten_db
            } else {
                sp_duck_db
            };
            let eff_rel = if mm_duck { mm_rel_ms } else { 320.0 };
            let duck_gain = self.ducker.process_trigger(eff_duck_trig, eff_atten, eff_rel);

            let (raw_al, raw_ar, pfl_al, pfl_ar) =
                self.deck_a.next_processed_frame(&params_a, peak_decay);
            let (raw_bl, raw_br, pfl_bl, pfl_br) =
                self.deck_b.next_processed_frame(&params_b, peak_decay);

            let (al, ar) =
                self.deck_a_fx
                    .process_frame(&self.deck_a_fx_shared, raw_al, raw_ar, live_bpm);
            let (bl, br) =
                self.deck_b_fx
                    .process_frame(&self.deck_b_fx_shared, raw_bl, raw_br, live_bpm);

            let decks_l = (al * gain_a + bl * gain_b) * duck_gain;
            let decks_r = (ar * gain_a + br * gain_b) * duck_gain;

            let ml = soft_limit((decks_l + mm_l + sp_l) * master_vol);
            let mr = soft_limit((decks_r + mm_r + sp_r) * master_vol);

            // Medidor LUFS mede apenas as músicas (Decks A/B), sem incluir voz/instrumentos do Mini Mix
            self.lufs_meter.process_frame(
                soft_limit(decks_l * master_vol),
                soft_limit(decks_r * master_vol),
            );

            self.master_peak_l = (self.master_peak_l * peak_decay).max(ml.abs());
            self.master_peak_r = (self.master_peak_r * peak_decay).max(mr.abs());
            if self.master_peak_l < 1e-6 {
                self.master_peak_l = 0.0;
            }
            if self.master_peak_r < 1e-6 {
                self.master_peak_r = 0.0;
            }

            let cl_raw = (if params_a.pfl { pfl_al } else { 0.0 }
                + if params_b.pfl { pfl_bl } else { 0.0 }
                + mm_pfl_l
                + sp_pfl_l)
                * cue_vol;
            let cr_raw = (if params_a.pfl { pfl_ar } else { 0.0 }
                + if params_b.pfl { pfl_br } else { 0.0 }
                + mm_pfl_r
                + sp_pfl_r)
                * cue_vol;
            let cl = soft_limit(cl_raw);
            let cr = soft_limit(cr_raw);

            match routing_mode {
                // MultiChannel Master + Cue (FLOW 8: USB OUT 1/2 PA + USB OUT 3/4 Fone)
                1 if channels >= 4 => {
                    frame[m_l_ch] = ml;
                    frame[m_r_ch] = mr;
                    frame[c_l_ch] = cl;
                    frame[c_r_ch] = cr;
                }
                // Split Mono Master / Cue
                2 if channels >= 2 => {
                    frame[m_l_ch] = soft_limit((ml + mr) * 0.5);
                    frame[c_l_ch] = soft_limit((cl + cr) * 0.5);
                }
                // Stereo Master (default)
                _ => {
                    if channels == 1 {
                        frame[0] = soft_limit((ml + mr) * 0.5);
                    } else if m_l_ch == m_r_ch {
                        frame[0] = ml;
                        frame[1] = mr;
                    } else {
                        frame[m_l_ch] = ml;
                        frame[m_r_ch] = mr;
                    }
                }
            }
        }

        self.deck_a.flush_peaks();
        self.deck_b.flush_peaks();
        self.sampler.flush_telemetry();
        self.minimix.flush_telemetry(self.ducker.current_gain());
        self.mixer
            .master_peak_l_bits
            .store(self.master_peak_l.to_bits(), Ordering::Relaxed);
        self.mixer
            .master_peak_r_bits
            .store(self.master_peak_r.to_bits(), Ordering::Relaxed);
        self.mixer
            .master_lufs_momentary_bits
            .store(self.lufs_meter.momentary_lufs().to_bits(), Ordering::Relaxed);
        self.mixer
            .master_lufs_short_bits
            .store(self.lufs_meter.short_term_lufs().to_bits(), Ordering::Relaxed);
    }
}

pub struct AudioEngine {
    pub deck_a: DeckHandle,
    pub deck_b: DeckHandle,
    pub deck_a_fx: Arc<DeckFxShared>,
    pub deck_b_fx: Arc<DeckFxShared>,
    pub sampler: SamplerHandle,
    pub minimix: MiniMixHandle,
    pub live_bpm_bits: Arc<AtomicU32>,
    pub mixer: Arc<MixerShared>,
    cb_state: Arc<Mutex<CallbackState>>,
    stream_failed: Arc<AtomicBool>,
    input_stream_failed: Arc<AtomicBool>,
    stream: Option<Stream>,
    input_stream: Option<Stream>,
    pub status: ActiveAudioStatus,
    pub cached_devices: Vec<AudioDeviceInfo>,
    pub cached_input_devices: Vec<AudioInputDeviceInfo>,
    pub asio_scanned: bool,
}

impl AudioEngine {
    pub fn start(
        cfg: &AudioConfig,
        sampler_cfg: &SamplerConfig,
        minimix_cfg: &MiniMixConfig,
    ) -> Self {
        let wants_asio = cfg
            .preferred_host
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case("ASIO"));
        let cached_devices = enumerate_audio_devices_safe(wants_asio);
        let cached_input_devices = enumerate_input_devices_safe(wants_asio);
        let initial_sr = cfg.sample_rate.clamp(32_000, 192_000);
        let (deck_a, cons_a) = DeckHandle::spawn(DeckId::A, initial_sr);
        let (deck_b, cons_b) = DeckHandle::spawn(DeckId::B, initial_sr);
        let deck_a_fx = Arc::new(DeckFxShared::new());
        let deck_b_fx = Arc::new(DeckFxShared::new());
        let (sampler, sampler_slot) = SamplerHandle::spawn(sampler_cfg);
        let (minimix, minimix_slot) = MiniMixHandle::spawn(minimix_cfg, initial_sr);
        let live_bpm_bits = Arc::new(AtomicU32::new(128.0_f32.to_bits()));
        let mixer = Arc::new(MixerShared::new(&cfg.routing));

        let cb_state = Arc::new(Mutex::new(CallbackState {
            deck_a: DeckAudioSlot::new(Arc::clone(&deck_a.shared), cons_a, initial_sr),
            deck_b: DeckAudioSlot::new(Arc::clone(&deck_b.shared), cons_b, initial_sr),
            deck_a_fx_shared: Arc::clone(&deck_a_fx),
            deck_b_fx_shared: Arc::clone(&deck_b_fx),
            deck_a_fx: DeckFxProcessor::new(initial_sr),
            deck_b_fx: DeckFxProcessor::new(initial_sr),
            sampler: sampler_slot,
            sampler_shared: Arc::clone(&sampler.shared),
            minimix: minimix_slot,
            minimix_grouped: Arc::clone(&minimix.grouped_layout),
            input_cons: None,
            ducker: AutoDucker::new(initial_sr),
            live_bpm_bits: Arc::clone(&live_bpm_bits),
            mixer: Arc::clone(&mixer),
            lufs_meter: LiveLufsMeter::new(initial_sr),
            master_peak_l: 0.0,
            master_peak_r: 0.0,
        }));

        let mut engine = Self {
            deck_a,
            deck_b,
            deck_a_fx,
            deck_b_fx,
            sampler,
            minimix,
            live_bpm_bits,
            mixer,
            cb_state,
            stream_failed: Arc::new(AtomicBool::new(false)),
            input_stream_failed: Arc::new(AtomicBool::new(false)),
            stream: None,
            input_stream: None,
            status: ActiveAudioStatus::default(),
            cached_devices,
            cached_input_devices,
            asio_scanned: wants_asio,
        };
        engine.reconfigure(cfg);
        engine
    }

    pub fn rescan_devices(&mut self, cfg: &AudioConfig) {
        let was_asio = self.status.is_asio && (self.stream.is_some() || self.input_stream.is_some());
        if was_asio {
            // ASIO só permite 1 driver carregado globalmente; soltar entrada e saída antes de escanear
            self.input_stream = None;
            self.stream = None;
        }
        self.cached_devices = enumerate_audio_devices_safe(true);
        self.cached_input_devices = enumerate_input_devices_safe(true);
        self.asio_scanned = true;
        if was_asio || !self.status.active || self.status.fallback_used {
            self.reconfigure(cfg);
        }
    }

    pub fn reconfigure(&mut self, cfg: &AudioConfig) {
        // Dropar entrada e saída ANTES de abrir novo stream (crítico para ASIO single-driver)
        self.input_stream = None;
        self.stream = None;
        self.stream_failed.store(false, Ordering::Release);
        self.input_stream_failed.store(false, Ordering::Release);
        self.mixer.apply_routing(&cfg.routing);

        let cb_for_in = Arc::clone(&self.cb_state);
        let cb_for_out = Arc::clone(&self.cb_state);
        let out_err_flag = Arc::clone(&self.stream_failed);
        let in_err_flag = Arc::clone(&self.input_stream_failed);

        match open_duplex_stream(
            cfg,
            out_err_flag,
            in_err_flag,
            move || {
                let (mut prod, cons) = RingBuffer::<LiveInputFrame>::new(LIVE_INPUT_RING_CAP);
                if let Ok(mut st) = cb_for_in.lock() {
                    st.input_cons = Some(cons);
                }
                move |frame: LiveInputFrame| {
                    let _ = prod.push(frame);
                }
            },
            move || {
                let cb_inner = Arc::clone(&cb_for_out);
                move |out: &mut [f32], ch: usize, sr: u32| {
                    if let Ok(mut state) = cb_inner.try_lock() {
                        state.render(out, ch, sr);
                    }
                }
            },
        ) {
            Ok((out_stream, in_stream, status)) => {
                if in_stream.is_none()
                    && let Ok(mut st) = self.cb_state.lock()
                {
                    st.input_cons = None;
                }
                self.deck_a.set_output_sample_rate(status.sample_rate);
                self.deck_b.set_output_sample_rate(status.sample_rate);
                self.input_stream = in_stream;
                self.stream = Some(out_stream);
                self.status = status;
            }
            Err(err) => {
                if let Ok(mut st) = self.cb_state.lock() {
                    st.input_cons = None;
                }
                log::warn!("Áudio operando em modo offline: {err}");
                self.status = ActiveAudioStatus {
                    active: false,
                    error_message: Some(err.to_string()),
                    ..ActiveAudioStatus::default()
                };
            }
        }
    }

    pub fn poll_recovery(&mut self, cfg: &AudioConfig) -> Option<String> {
        // Isolamento de falha: se apenas a ENTRADA cair, os Decks e Samples continuam tocando!
        if self.input_stream_failed.swap(false, Ordering::AcqRel)
            && !self.stream_failed.load(Ordering::Acquire)
        {
            self.input_stream = None;
            if let Ok(mut st) = self.cb_state.lock() {
                st.input_cons = None;
            }
            self.status.input_active = false;
            self.status.input_channels = 0;
            self.status.duplex_shared_asio = false;
            self.status.input_error = Some("Entrada desconectada".to_string());
            return Some(
                "Entrada ao vivo desconectada — Decks e Samples continuam tocando normalmente."
                    .to_string(),
            );
        }

        if !self.stream_failed.swap(false, Ordering::AcqRel) {
            return None;
        }
        self.input_stream = None;
        self.stream = None;
        let wants_asio = cfg
            .preferred_host
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case("ASIO"));
        self.cached_devices = enumerate_audio_devices_safe(wants_asio);
        self.cached_input_devices = enumerate_input_devices_safe(wants_asio);
        self.asio_scanned = wants_asio;
        self.reconfigure(cfg);
        if self.status.active {
            Some(format!(
                "Placa externa desconectada — alternado para {}: {}",
                self.status.host_name, self.status.device_name
            ))
        } else {
            Some("Dispositivo de áudio desconectado (áudio offline).".to_string())
        }
    }

    pub fn panic_fx_all(&self) {
        self.minimix.panic_fx();
        self.deck_a_fx.reset_all();
        self.deck_b_fx.reset_all();
    }

    pub fn set_live_bpm(&self, bpm: f32) {
        if bpm.is_finite() && (40.0..=240.0).contains(&bpm) {
            self.live_bpm_bits.store(bpm.to_bits(), Ordering::Relaxed);
        }
    }

    pub fn deck(&self, id: DeckId) -> &DeckHandle {
        match id {
            DeckId::A => &self.deck_a,
            DeckId::B => &self.deck_b,
        }
    }

    pub fn deck_fx(&self, id: DeckId) -> &Arc<DeckFxShared> {
        match id {
            DeckId::A => &self.deck_a_fx,
            DeckId::B => &self.deck_b_fx,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_cb(
        sr: u32,
        shared_a: Arc<DeckShared>,
        cons_a: Consumer<AudioFrame>,
        shared_b: Arc<DeckShared>,
        cons_b: Consumer<AudioFrame>,
        mixer: Arc<MixerShared>,
    ) -> (CallbackState, SamplerHandle, MiniMixHandle, rtrb::Producer<LiveInputFrame>) {
        let sp_cfg = SamplerConfig::default();
        let mm_cfg = MiniMixConfig::default();
        let (sp_h, sp_slot) = SamplerHandle::spawn(&sp_cfg);
        let (mm_h, mm_slot) = MiniMixHandle::spawn(&mm_cfg, sr);
        let (in_prod, in_cons) = RingBuffer::<LiveInputFrame>::new(4096);
        let cb = CallbackState {
            deck_a: DeckAudioSlot::new(shared_a, cons_a, sr),
            deck_b: DeckAudioSlot::new(shared_b, cons_b, sr),
            deck_a_fx_shared: Arc::new(DeckFxShared::new()),
            deck_b_fx_shared: Arc::new(DeckFxShared::new()),
            deck_a_fx: DeckFxProcessor::new(sr),
            deck_b_fx: DeckFxProcessor::new(sr),
            sampler: sp_slot,
            sampler_shared: Arc::clone(&sp_h.shared),
            minimix: mm_slot,
            minimix_grouped: Arc::clone(&mm_h.grouped_layout),
            input_cons: Some(in_cons),
            ducker: AutoDucker::new(sr),
            live_bpm_bits: Arc::new(AtomicU32::new(128.0_f32.to_bits())),
            mixer,
            lufs_meter: LiveLufsMeter::new(sr),
            master_peak_l: 0.0,
            master_peak_r: 0.0,
        };
        (cb, sp_h, mm_h, in_prod)
    }

    #[test]
    fn test_callback_state_updates_vu_peaks_and_live_lufs() {
        let sr = 48_000u32;
        let shared_a = Arc::new(DeckShared::new());
        let shared_b = Arc::new(DeckShared::new());
        let (mut prod_a, cons_a) = RingBuffer::<AudioFrame>::new(sr as usize + 1024);
        let (_prod_b, cons_b) = RingBuffer::<AudioFrame>::new(1024);
        let mixer = Arc::new(MixerShared::new(&ChannelRouting::default()));
        let (mut cb, _, _, _) =
            make_test_cb(sr, Arc::clone(&shared_a), cons_a, Arc::clone(&shared_b), cons_b, Arc::clone(&mixer));

        shared_a.playing.store(true, Ordering::Release);
        let epoch = shared_a.epoch.load(Ordering::Acquire);
        for i in 0..sr as usize {
            let s = (std::f64::consts::TAU * 1000.0 * i as f64 / sr as f64).sin() as f32 * 0.6;
            prod_a
                .push(AudioFrame {
                    epoch,
                    source_frame: i as u64,
                    left: s,
                    right: s,
                })
                .unwrap();
        }

        let mut out = vec![0.0f32; 512 * 2];
        let mut rendered = 0usize;
        while rendered < sr as usize {
            cb.render(&mut out, 2, sr);
            rendered += 512;
        }

        let (pa_l, pa_r) = shared_a.peaks();
        let (pm_l, pm_r) = mixer.master_peaks();
        let (lufs_m, _) = mixer.master_lufs();
        assert!(pa_l > 0.2 && pa_r > 0.2, "deck_a peaks=({pa_l}, {pa_r})");
        assert!(pm_l > 0.2 && pm_r > 0.2, "master peaks=({pm_l}, {pm_r})");
        assert!(lufs_m > -25.0, "expected momentary LUFS > -25, got {lufs_m}");

        shared_a.playing.store(false, Ordering::Release);
        for _ in 0..((sr as f64 * 4.5) as usize / 512) {
            cb.render(&mut out, 2, sr);
        }

        let (pa_l2, pa_r2) = shared_a.peaks();
        let (pm_l2, pm_r2) = mixer.master_peaks();
        let (lufs_m2, _) = mixer.master_lufs();
        assert!(
            pa_l2 < 0.01 && pa_r2 < 0.01,
            "expected decayed deck_a peaks, got ({pa_l2}, {pa_r2})"
        );
        assert!(
            pm_l2 < 0.01 && pm_r2 < 0.01,
            "expected decayed master peaks, got ({pm_l2}, {pm_r2})"
        );
        assert!(
            lufs_m2 < -45.0,
            "expected decayed momentary LUFS < -45, got {lufs_m2}"
        );
    }

    #[test]
    fn test_callback_state_mixes_both_decks_simultaneously() {
        let sr = 48_000u32;
        let shared_a = Arc::new(DeckShared::new());
        let shared_b = Arc::new(DeckShared::new());
        let (mut prod_a, cons_a) = RingBuffer::<AudioFrame>::new(sr as usize + 1024);
        let (mut prod_b, cons_b) = RingBuffer::<AudioFrame>::new(sr as usize + 1024);
        let mixer = Arc::new(MixerShared::new(&ChannelRouting::default()));
        mixer.set_crossfader(0.0);
        let (mut cb, _, _, _) =
            make_test_cb(sr, Arc::clone(&shared_a), cons_a, Arc::clone(&shared_b), cons_b, Arc::clone(&mixer));

        shared_a.playing.store(true, Ordering::Release);
        shared_b.playing.store(true, Ordering::Release);
        let epoch_a = shared_a.epoch.load(Ordering::Acquire);
        let epoch_b = shared_b.epoch.load(Ordering::Acquire);
        for i in 0..sr as usize {
            let sa = (std::f64::consts::TAU * 440.0 * i as f64 / sr as f64).sin() as f32 * 0.45;
            let sb = (std::f64::consts::TAU * 880.0 * i as f64 / sr as f64).sin() as f32 * 0.45;
            prod_a
                .push(AudioFrame {
                    epoch: epoch_a,
                    source_frame: i as u64,
                    left: sa,
                    right: sa,
                })
                .unwrap();
            prod_b
                .push(AudioFrame {
                    epoch: epoch_b,
                    source_frame: i as u64,
                    left: sb,
                    right: sb,
                })
                .unwrap();
        }

        let (ga, gb) = equal_power_crossfade(0.0);
        let master_vol = mixer.master_vol();
        let mut out = vec![0.0f32; 512 * 2];
        let mut rendered = 0usize;
        let mut max_diff_vs_a = 0.0_f32;
        let mut max_diff_vs_b = 0.0_f32;
        while rendered + 512 <= sr as usize {
            cb.render(&mut out, 2, sr);
            if rendered >= 1024 {
                for frame in 0..512 {
                    let i = rendered + frame;
                    let sa =
                        (std::f64::consts::TAU * 440.0 * i as f64 / sr as f64).sin() as f32 * 0.45;
                    let sb =
                        (std::f64::consts::TAU * 880.0 * i as f64 / sr as f64).sin() as f32 * 0.45;
                    let only_a = soft_limit(sa * ga * master_vol);
                    let only_b = soft_limit(sb * gb * master_vol);
                    let mixed = out[frame * 2];
                    max_diff_vs_a = max_diff_vs_a.max((mixed - only_a).abs());
                    max_diff_vs_b = max_diff_vs_b.max((mixed - only_b).abs());
                }
            }
            rendered += 512;
        }

        let (pa_l, pa_r) = shared_a.peaks();
        let (pb_l, pb_r) = shared_b.peaks();
        let (pm_l, pm_r) = mixer.master_peaks();
        let (lufs_m, _) = mixer.master_lufs();
        assert!(pa_l > 0.2 && pa_r > 0.2, "deck_a peaks=({pa_l}, {pa_r})");
        assert!(pb_l > 0.2 && pb_r > 0.2, "deck_b peaks=({pb_l}, {pb_r})");
        assert!(pm_l > 0.2 && pm_r > 0.2, "master peaks=({pm_l}, {pm_r})");
        assert!(lufs_m > -25.0, "expected momentary LUFS > -25, got {lufs_m}");
        assert!(
            max_diff_vs_a > 0.2 && max_diff_vs_b > 0.2,
            "expected both decks summed simultaneously (diff_a={max_diff_vs_a}, diff_b={max_diff_vs_b})"
        );
    }

    #[test]
    fn test_pfl_is_pre_fader_when_channel_volume_is_zero() {
        let sr = 48_000u32;
        let shared_a = Arc::new(DeckShared::new());
        let shared_b = Arc::new(DeckShared::new());
        let (_prod_a, cons_a) = RingBuffer::<AudioFrame>::new(1024);
        let (mut prod_b, cons_b) = RingBuffer::<AudioFrame>::new(2048);
        let routing = ChannelRouting::MultiChannel {
            master_pair: (0, 1),
            cue_pair: (2, 3),
        };
        let mixer = Arc::new(MixerShared::new(&routing));
        let (mut cb, _, _, _) =
            make_test_cb(sr, Arc::clone(&shared_a), cons_a, Arc::clone(&shared_b), cons_b, Arc::clone(&mixer));

        shared_b.set_volume(0.0);
        shared_b.pfl_cue.store(true, Ordering::Release);
        shared_b.playing.store(true, Ordering::Release);
        let epoch_b = shared_b.epoch.load(Ordering::Acquire);
        for i in 0..1024 {
            let s = (std::f64::consts::TAU * 440.0 * i as f64 / sr as f64).sin() as f32 * 0.5;
            prod_b
                .push(AudioFrame {
                    epoch: epoch_b,
                    source_frame: i as u64,
                    left: s,
                    right: s,
                })
                .unwrap();
        }

        let mut out = vec![0.0f32; 512 * 4];
        cb.render(&mut out, 4, sr);

        let max_master = (0..512)
            .map(|i| out[i * 4].abs().max(out[i * 4 + 1].abs()))
            .fold(0.0f32, f32::max);
        let max_cue = (256..512)
            .map(|i| out[i * 4 + 2].abs().max(out[i * 4 + 3].abs()))
            .fold(0.0f32, f32::max);

        assert!(max_master < 1e-6, "expected silent master, got {max_master}");
        assert!(max_cue > 0.1, "expected audible pre-fader cue, got {max_cue}");
    }

    #[test]
    fn test_pause_ramps_down_smoothly_without_hard_cut() {
        let sr = 48_000u32;
        let shared_a = Arc::new(DeckShared::new());
        let shared_b = Arc::new(DeckShared::new());
        let (mut prod_a, cons_a) = RingBuffer::<AudioFrame>::new(2048);
        let (_prod_b, cons_b) = RingBuffer::<AudioFrame>::new(1024);
        let mixer = Arc::new(MixerShared::new(&ChannelRouting::default()));
        let (mut cb, _, _, _) =
            make_test_cb(sr, Arc::clone(&shared_a), cons_a, Arc::clone(&shared_b), cons_b, Arc::clone(&mixer));

        shared_a.playing.store(true, Ordering::Release);
        let epoch = shared_a.epoch.load(Ordering::Acquire);
        for i in 0..1024 {
            prod_a
                .push(AudioFrame {
                    epoch,
                    source_frame: i as u64,
                    left: 0.5,
                    right: 0.5,
                })
                .unwrap();
        }

        let mut warmup = vec![0.0f32; 256 * 2];
        cb.render(&mut warmup, 2, sr);

        shared_a.playing.store(false, Ordering::Release);
        let mut paused_out = vec![0.0f32; 256 * 2];
        cb.render(&mut paused_out, 2, sr);

        assert!(
            paused_out[0].abs() > 0.05,
            "expected smooth ramp-down start, got {}",
            paused_out[0]
        );
        assert!(
            paused_out[64 * 2].abs() < paused_out[0].abs(),
            "expected ramp-down to attenuate over time"
        );
        assert!(
            paused_out[128 * 2..].iter().all(|s| s.abs() < 1e-6),
            "expected silence after 128-sample pause ramp"
        );
    }

    #[test]
    fn test_seek_drains_over_4096_stale_frames_without_zero_glitch() {
        let sr = 48_000u32;
        let shared_a = Arc::new(DeckShared::new());
        let shared_b = Arc::new(DeckShared::new());
        let (mut prod_a, cons_a) = RingBuffer::<AudioFrame>::new(8_192);
        let (_prod_b, cons_b) = RingBuffer::<AudioFrame>::new(1024);
        let mixer = Arc::new(MixerShared::new(&ChannelRouting::default()));
        let (mut cb, _, _, _) =
            make_test_cb(sr, Arc::clone(&shared_a), cons_a, Arc::clone(&shared_b), cons_b, Arc::clone(&mixer));

        for i in 0..6_000 {
            prod_a
                .push(AudioFrame {
                    epoch: 1,
                    source_frame: i as u64,
                    left: 0.1,
                    right: 0.1,
                })
                .unwrap();
        }
        for i in 0..512 {
            prod_a
                .push(AudioFrame {
                    epoch: 2,
                    source_frame: 10_000 + i as u64,
                    left: 0.6,
                    right: 0.6,
                })
                .unwrap();
        }

        shared_a.epoch.store(2, Ordering::Release);
        shared_a.playing.store(true, Ordering::Release);

        let mut out = vec![0.0f32; 256 * 2];
        cb.render(&mut out, 2, sr);

        assert!(
            out[0] > 0.002,
            "expected epoch 2 immediately on first sample without zero gap, got {}",
            out[0]
        );
        assert!(
            out[128 * 2] > 0.35,
            "expected full epoch 2 amplitude after ramp-in, got {}",
            out[128 * 2]
        );
        assert_eq!(shared_a.position_frames.load(Ordering::Relaxed), 10_255);
    }

    #[test]
    fn test_callback_mixes_decks_sampler_minimix_and_ducks() {
        let sr = 48_000u32;
        let shared_a = Arc::new(DeckShared::new());
        let shared_b = Arc::new(DeckShared::new());
        let (_prod_a, cons_a) = RingBuffer::<AudioFrame>::new(1024);
        let (_prod_b, cons_b) = RingBuffer::<AudioFrame>::new(1024);
        let mixer = Arc::new(MixerShared::new(&ChannelRouting::default()));
        let (mut cb, sp_h, mm_h, mut in_prod) =
            make_test_cb(sr, Arc::clone(&shared_a), cons_a, Arc::clone(&shared_b), cons_b, Arc::clone(&mixer));

        // Carrega um sample curto e dispara no pad 0
        let pcm = vec![16_000i16; 1024 * 2];
        sp_h.set_pad_audio(
            0,
            Some(Arc::new(crate::audio::sampler::SampleAudio::from_stereo_i16(pcm, sr))),
        );
        sp_h.press_pad(0);

        // Injeta voz no canal 1 da FLOW 8 (USB IN 1)
        let mut mm_cfg = MiniMixConfig::default();
        mm_cfg.channels[0].duck_enabled = true;
        mm_cfg.channels[0].comp_enabled = false;
        mm_h.update_channel(0, &mm_cfg.channels[0]);
        for _ in 0..512 {
            in_prod
                .push(LiveInputFrame {
                    samples: [0.35, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.9, 0.9],
                    valid_channels: 10,
                })
                .unwrap();
        }

        let mut out = vec![0.0f32; 512 * 2];
        cb.render(&mut out, 2, sr);

        let max_out = out.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        assert!(max_out > 0.3, "expected combined sampler + FLOW 8 output, got {max_out}");
        assert!(mm_h.shared.duck_gain() < 0.95, "expected ducking triggered by mic");
        assert!(mm_h.shared.in_9_10_peak() > 0.8);
    }
}
