pub mod deck;
pub mod decode;
pub mod devices;
pub mod dsp;
pub mod formant;

use crate::audio::deck::{AudioFrame, DeckHandle, DeckId, DeckShared};
use crate::audio::devices::{
    ActiveAudioStatus, AudioDeviceInfo, enumerate_audio_devices, open_output_stream,
};
use crate::audio::dsp::{LiveLufsMeter, ThreeBandEq, equal_power_crossfade, soft_limit};
use crate::config::{AudioConfig, ChannelRouting};
use cpal::Stream;
use rtrb::Consumer;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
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

struct DeckAudioSlot {
    shared: Arc<DeckShared>,
    cons: Consumer<AudioFrame>,
    eq: ThreeBandEq,
    ramp: f32,
    peak_l: f32,
    peak_r: f32,
}

impl DeckAudioSlot {
    fn new(shared: Arc<DeckShared>, cons: Consumer<AudioFrame>, sample_rate: u32) -> Self {
        Self {
            shared,
            cons,
            eq: ThreeBandEq::new(sample_rate),
            ramp: 0.0,
            peak_l: 0.0,
            peak_r: 0.0,
        }
    }

    #[inline]
    fn drain_stale_epochs(&mut self, current_epoch: u64) {
        for _ in 0..4096 {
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
    fn next_processed_frame(&mut self, sample_rate: u32, peak_decay: f32) -> (f32, f32, bool) {
        self.eq.set_sample_rate(sample_rate);
        let (low, mid, high) = self.shared.eq_gains();
        self.eq.set_gains(low, mid, high);

        let current_epoch = self.shared.epoch.load(Ordering::Acquire);
        self.drain_stale_epochs(current_epoch);

        let is_playing = self.shared.playing.load(Ordering::Acquire);
        let mut raw_l = 0.0f32;
        let mut raw_r = 0.0f32;

        if is_playing
            && let Ok(frame) = self.cons.pop()
            && frame.epoch == current_epoch
        {
            raw_l = frame.left;
            raw_r = frame.right;
            self.shared
                .position_frames
                .store(frame.source_frame, Ordering::Relaxed);
        }

        let target_ramp = if is_playing { 1.0 } else { 0.0 };
        let step = 1.0 / 128.0;
        if self.ramp < target_ramp {
            self.ramp = (self.ramp + step).min(1.0);
        } else if self.ramp > target_ramp {
            self.ramp = (self.ramp - step).max(0.0);
        }

        let vol = self.shared.volume() * self.shared.lufs_gain() * self.ramp;
        let (el, er) = self.eq.process_frame(raw_l, raw_r);
        let out_l = el * vol;
        let out_r = er * vol;

        self.peak_l = (self.peak_l * peak_decay).max(out_l.abs().min(1.2));
        self.peak_r = (self.peak_r * peak_decay).max(out_r.abs().min(1.2));
        if self.peak_l < 1e-6 {
            self.peak_l = 0.0;
        }
        if self.peak_r < 1e-6 {
            self.peak_r = 0.0;
        }

        let pfl = self.shared.pfl_cue.load(Ordering::Relaxed);
        (out_l, out_r, pfl)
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

struct CallbackState {
    deck_a: DeckAudioSlot,
    deck_b: DeckAudioSlot,
    mixer: Arc<MixerShared>,
    lufs_meter: LiveLufsMeter,
    master_peak_l: f32,
    master_peak_r: f32,
}

impl CallbackState {
    fn render(&mut self, output: &mut [f32], channels: usize, sample_rate: u32) {
        if channels == 0 {
            return;
        }
        let sr = sample_rate.max(32_000);
        self.lufs_meter.set_sample_rate(sr);
        let peak_decay = (-1.0_f32 / (0.16_f32 * sr as f32)).exp();

        let crossfader = self.mixer.crossfader();
        let (gain_a, gain_b) = equal_power_crossfade(crossfader);
        let master_vol = self.mixer.master_vol();
        let cue_vol = self.mixer.cue_vol();

        let routing_mode = self.mixer.routing_mode.load(Ordering::Relaxed);
        let m_l_ch = (self.mixer.master_ch_l.load(Ordering::Relaxed) as usize).min(channels - 1);
        let m_r_ch = (self.mixer.master_ch_r.load(Ordering::Relaxed) as usize).min(channels - 1);
        let c_l_ch = (self.mixer.cue_ch_l.load(Ordering::Relaxed) as usize).min(channels - 1);
        let c_r_ch = (self.mixer.cue_ch_r.load(Ordering::Relaxed) as usize).min(channels - 1);

        for frame in output.chunks_exact_mut(channels) {
            let (al, ar, pfl_a) = self.deck_a.next_processed_frame(sr, peak_decay);
            let (bl, br, pfl_b) = self.deck_b.next_processed_frame(sr, peak_decay);

            let ml = soft_limit((al * gain_a + bl * gain_b) * master_vol);
            let mr = soft_limit((ar * gain_a + br * gain_b) * master_vol);

            self.lufs_meter.process_frame(ml, mr);

            self.master_peak_l = (self.master_peak_l * peak_decay).max(ml.abs());
            self.master_peak_r = (self.master_peak_r * peak_decay).max(mr.abs());
            if self.master_peak_l < 1e-6 {
                self.master_peak_l = 0.0;
            }
            if self.master_peak_r < 1e-6 {
                self.master_peak_r = 0.0;
            }

            let cl_raw = (if pfl_a { al } else { 0.0 } + if pfl_b { bl } else { 0.0 }) * cue_vol;
            let cr_raw = (if pfl_a { ar } else { 0.0 } + if pfl_b { br } else { 0.0 }) * cue_vol;
            let cl = soft_limit(cl_raw);
            let cr = soft_limit(cr_raw);

            match routing_mode {
                // MultiChannel Master + Cue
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
    pub mixer: Arc<MixerShared>,
    cb_state: Arc<Mutex<CallbackState>>,
    stream_failed: Arc<std::sync::atomic::AtomicBool>,
    stream: Option<Stream>,
    pub status: ActiveAudioStatus,
    pub cached_devices: Vec<AudioDeviceInfo>,
}

impl AudioEngine {
    pub fn start(cfg: &AudioConfig) -> Self {
        let cached_devices = enumerate_audio_devices();
        let initial_sr = cfg.sample_rate.clamp(32_000, 192_000);
        let (deck_a, cons_a) = DeckHandle::spawn(DeckId::A, initial_sr);
        let (deck_b, cons_b) = DeckHandle::spawn(DeckId::B, initial_sr);
        let mixer = Arc::new(MixerShared::new(&cfg.routing));

        let cb_state = Arc::new(Mutex::new(CallbackState {
            deck_a: DeckAudioSlot::new(Arc::clone(&deck_a.shared), cons_a, initial_sr),
            deck_b: DeckAudioSlot::new(Arc::clone(&deck_b.shared), cons_b, initial_sr),
            mixer: Arc::clone(&mixer),
            lufs_meter: LiveLufsMeter::new(initial_sr),
            master_peak_l: 0.0,
            master_peak_r: 0.0,
        }));

        let mut engine = Self {
            deck_a,
            deck_b,
            mixer,
            cb_state,
            stream_failed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            stream: None,
            status: ActiveAudioStatus::default(),
            cached_devices,
        };
        engine.reconfigure(cfg);
        engine
    }

    pub fn rescan_devices(&mut self, cfg: &AudioConfig) {
        let was_asio = self.status.is_asio && self.stream.is_some();
        if was_asio {
            // ASIO only permits one loaded driver at a time globally; release before scanning all drivers
            self.stream = None;
        }
        self.cached_devices = enumerate_audio_devices();
        if was_asio || !self.status.active || self.status.fallback_used {
            self.reconfigure(cfg);
        }
    }

    pub fn reconfigure(&mut self, cfg: &AudioConfig) {
        // Drop active stream BEFORE opening new stream (critical for ASIO single-driver constraint)
        self.stream = None;
        self.stream_failed.store(false, Ordering::Release);
        self.mixer.apply_routing(&cfg.routing);

        let cb_ref = Arc::clone(&self.cb_state);
        let err_flag = Arc::clone(&self.stream_failed);
        match open_output_stream(cfg, err_flag, move || {
            let cb_inner = Arc::clone(&cb_ref);
            move |out: &mut [f32], ch: usize, sr: u32| {
                if let Ok(mut state) = cb_inner.try_lock() {
                    state.render(out, ch, sr);
                }
            }
        }) {
            Ok((stream, status)) => {
                self.deck_a.set_output_sample_rate(status.sample_rate);
                self.deck_b.set_output_sample_rate(status.sample_rate);
                self.stream = Some(stream);
                self.status = status;
            }
            Err(err) => {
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
        if !self.stream_failed.swap(false, Ordering::AcqRel) {
            return None;
        }
        self.stream = None;
        self.cached_devices = enumerate_audio_devices();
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

    pub fn deck(&self, id: DeckId) -> &DeckHandle {
        match id {
            DeckId::A => &self.deck_a,
            DeckId::B => &self.deck_b,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtrb::RingBuffer;

    #[test]
    fn test_callback_state_updates_vu_peaks_and_live_lufs() {
        let sr = 48_000u32;
        let shared_a = Arc::new(DeckShared::new());
        let shared_b = Arc::new(DeckShared::new());
        let (mut prod_a, cons_a) = RingBuffer::<AudioFrame>::new(sr as usize + 1024);
        let (_prod_b, cons_b) = RingBuffer::<AudioFrame>::new(1024);
        let mixer = Arc::new(MixerShared::new(&ChannelRouting::default()));

        let mut cb = CallbackState {
            deck_a: DeckAudioSlot::new(Arc::clone(&shared_a), cons_a, sr),
            deck_b: DeckAudioSlot::new(Arc::clone(&shared_b), cons_b, sr),
            mixer: Arc::clone(&mixer),
            lufs_meter: LiveLufsMeter::new(sr),
            master_peak_l: 0.0,
            master_peak_r: 0.0,
        };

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

        // Pause deck A and render 4.5s of silence so both peaks and momentary LUFS decay cleanly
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

        let mut cb = CallbackState {
            deck_a: DeckAudioSlot::new(Arc::clone(&shared_a), cons_a, sr),
            deck_b: DeckAudioSlot::new(Arc::clone(&shared_b), cons_b, sr),
            mixer: Arc::clone(&mixer),
            lufs_meter: LiveLufsMeter::new(sr),
            master_peak_l: 0.0,
            master_peak_r: 0.0,
        };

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
            // After ramp completes, compare rendered output against each single deck alone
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
}
