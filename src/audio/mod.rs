pub mod deck;
pub mod decode;
pub mod devices;
pub mod dsp;
pub mod formant;

use crate::audio::deck::{AudioFrame, DeckHandle, DeckId, DeckShared};
use crate::audio::decode::TrackAudio;
use crate::audio::devices::{
    ActiveAudioStatus, AudioDeviceInfo, enumerate_audio_devices, open_output_stream,
};
use crate::audio::dsp::{LiveLufsMeter, ThreeBandEq, equal_power_crossfade, soft_limit};
use crate::config::{AudioConfig, ChannelRouting};
use cpal::Stream;
use rtrb::Consumer;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const VH_PAD_COUNT: usize = 8;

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
    // Independent Audio Preview controls
    pub preview_playing: AtomicBool,
    pub preview_vol_bits: AtomicU32,
    pub preview_pos_frames: AtomicU64,
    pub preview_total_frames: AtomicU64,
    pub preview_sr: AtomicU32,
    // VH / Carimbo Sampler controls
    pub vh_vol_bits: AtomicU32,
    pub vh_auto_duck: AtomicBool,
    pub vh_active_mask: AtomicU8,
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
            preview_playing: AtomicBool::new(false),
            preview_vol_bits: AtomicU32::new(0.90_f32.to_bits()),
            preview_pos_frames: AtomicU64::new(0),
            preview_total_frames: AtomicU64::new(0),
            preview_sr: AtomicU32::new(44_100),
            vh_vol_bits: AtomicU32::new(1.0_f32.to_bits()),
            vh_auto_duck: AtomicBool::new(true),
            vh_active_mask: AtomicU8::new(0),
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
    pub fn preview_vol(&self) -> f32 {
        f32::from_bits(self.preview_vol_bits.load(Ordering::Relaxed)).clamp(0.0, 1.5)
    }

    #[inline]
    pub fn set_preview_vol(&self, vol: f32) {
        self.preview_vol_bits
            .store(vol.clamp(0.0, 1.5).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn vh_vol(&self) -> f32 {
        f32::from_bits(self.vh_vol_bits.load(Ordering::Relaxed)).clamp(0.0, 1.5)
    }

    #[inline]
    pub fn set_vh_vol(&self, vol: f32) {
        self.vh_vol_bits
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

    #[inline]
    pub fn is_vh_playing(&self, index: usize) -> bool {
        if index >= VH_PAD_COUNT {
            return false;
        }
        (self.vh_active_mask.load(Ordering::Relaxed) & (1u8 << index)) != 0
    }
}

struct DeckAudioSlot {
    shared: Arc<DeckShared>,
    cons: Consumer<AudioFrame>,
    eq: ThreeBandEq,
    ramp: f32,
    fade_gain: f32,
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
            fade_gain: 1.0,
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
    fn next_processed_frame(&mut self, sample_rate: u32) -> (f32, f32, bool) {
        self.eq.set_sample_rate(sample_rate);
        let (low, mid, high) = self.shared.eq_gains();
        self.eq.set_gains(low, mid, high);

        let current_epoch = self.shared.epoch.load(Ordering::Acquire);
        self.drain_stale_epochs(current_epoch);

        let mut is_playing = self.shared.playing.load(Ordering::Acquire);
        let fade_out = self.shared.fade_out_active.load(Ordering::Acquire);
        if is_playing && fade_out {
            let step = 1.0 / (3.0 * sample_rate.max(8_000) as f32);
            self.fade_gain = (self.fade_gain - step).max(0.0);
            if self.fade_gain <= 0.0001 {
                self.fade_gain = 1.0;
                self.shared.playing.store(false, Ordering::Release);
                self.shared.fade_out_active.store(false, Ordering::Release);
                is_playing = false;
            }
        } else if !fade_out && self.fade_gain < 1.0 {
            self.fade_gain = (self.fade_gain + 1.0 / 256.0).min(1.0);
        }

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

        let vol = self.shared.volume() * self.shared.lufs_gain() * self.ramp * self.fade_gain;
        let (el, er) = self.eq.process_frame(raw_l, raw_r);
        let out_l = el * vol;
        let out_r = er * vol;

        self.peak_l = (self.peak_l * 0.9992).max(out_l.abs().min(1.2));
        self.peak_r = (self.peak_r * 0.9992).max(out_r.abs().min(1.2));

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

#[inline]
fn sample_track_linear(audio: &TrackAudio, pos_f: f64) -> (f32, f32) {
    let total = (audio.pcm_i16.len() / 2).min(audio.total_frames as usize);
    if total == 0 || pos_f < 0.0 {
        return (0.0, 0.0);
    }
    let idx = pos_f.floor() as usize;
    if idx >= total {
        return (0.0, 0.0);
    }
    let frac = (pos_f - idx as f64) as f32;
    let next_idx = (idx + 1).min(total - 1);
    let inv = 1.0_f32 / 32768.0_f32;
    let l0 = audio.pcm_i16[idx * 2] as f32 * inv;
    let r0 = audio.pcm_i16[idx * 2 + 1] as f32 * inv;
    let l1 = audio.pcm_i16[next_idx * 2] as f32 * inv;
    let r1 = audio.pcm_i16[next_idx * 2 + 1] as f32 * inv;
    (l0 + (l1 - l0) * frac, r0 + (r1 - r0) * frac)
}

struct PreviewSlot {
    audio: Option<Arc<TrackAudio>>,
    pos: f64,
}

impl PreviewSlot {
    fn new() -> Self {
        Self {
            audio: None,
            pos: 0.0,
        }
    }

    #[inline]
    fn next_frame(&mut self, output_sr: u32, mixer: &MixerShared) -> (f32, f32) {
        if !mixer.preview_playing.load(Ordering::Relaxed) {
            return (0.0, 0.0);
        }
        let Some(audio) = &self.audio else {
            mixer.preview_playing.store(false, Ordering::Relaxed);
            return (0.0, 0.0);
        };
        let total = audio.total_frames as usize;
        if total == 0 || self.pos >= total as f64 {
            self.pos = 0.0;
            mixer.preview_pos_frames.store(0, Ordering::Relaxed);
            mixer.preview_playing.store(false, Ordering::Relaxed);
            return (0.0, 0.0);
        }
        let (l, r) = sample_track_linear(audio, self.pos);
        let step = (audio.sample_rate.max(8_000) as f64) / (output_sr.max(8_000) as f64);
        self.pos += step;
        mixer
            .preview_pos_frames
            .store(self.pos as u64, Ordering::Relaxed);
        let vol = mixer.preview_vol();
        (l * vol, r * vol)
    }
}

struct VhPadSlot {
    audio: Option<Arc<TrackAudio>>,
    pos: Option<f64>,
    gain: f32,
}

impl Default for VhPadSlot {
    fn default() -> Self {
        Self {
            audio: None,
            pos: None,
            gain: 1.0,
        }
    }
}

struct VhSamplerState {
    pads: [VhPadSlot; VH_PAD_COUNT],
    duck_gain: f32,
}

impl VhSamplerState {
    fn new() -> Self {
        Self {
            pads: std::array::from_fn(|_| VhPadSlot::default()),
            duck_gain: 1.0,
        }
    }

    #[inline]
    fn next_frame(&mut self, output_sr: u32, mixer: &MixerShared) -> (f32, f32, f32) {
        let mut sum_l = 0.0f32;
        let mut sum_r = 0.0f32;
        let mut mask = 0u8;
        let sr_out = output_sr.max(8_000) as f64;

        for (i, pad) in self.pads.iter_mut().enumerate() {
            if let (Some(audio), Some(pos)) = (&pad.audio, &mut pad.pos) {
                let total = audio.total_frames as usize;
                if total > 0 && *pos < total as f64 {
                    let (l, r) = sample_track_linear(audio, *pos);
                    sum_l += l * pad.gain;
                    sum_r += r * pad.gain;
                    let step = (audio.sample_rate.max(8_000) as f64) / sr_out;
                    *pos += step;
                    mask |= 1u8 << i;
                } else {
                    pad.pos = None;
                }
            }
        }

        mixer.vh_active_mask.store(mask, Ordering::Relaxed);

        let any_active = mask != 0;
        let target_duck = if any_active && mixer.vh_auto_duck.load(Ordering::Relaxed) {
            0.56 // ~-5 dB gentle ducking so carimbo/vinheta cuts cleanly
        } else {
            1.0
        };
        let coeff = if target_duck < self.duck_gain {
            1.0 / (0.04 * sr_out as f32) // fast 40ms attack
        } else {
            1.0 / (0.35 * sr_out as f32) // smooth 350ms release
        };
        self.duck_gain += (target_duck - self.duck_gain) * coeff.min(1.0);

        let vh_vol = mixer.vh_vol();
        (sum_l * vh_vol, sum_r * vh_vol, self.duck_gain)
    }
}

struct CallbackState {
    deck_a: DeckAudioSlot,
    deck_b: DeckAudioSlot,
    preview: PreviewSlot,
    vh: VhSamplerState,
    lufs_meter: LiveLufsMeter,
    mixer: Arc<MixerShared>,
    master_peak_l: f32,
    master_peak_r: f32,
}

impl CallbackState {
    fn render(&mut self, output: &mut [f32], channels: usize, sample_rate: u32) {
        if channels == 0 {
            return;
        }
        self.lufs_meter.set_sample_rate(sample_rate);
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
            let (al, ar, pfl_a) = self.deck_a.next_processed_frame(sample_rate);
            let (bl, br, pfl_b) = self.deck_b.next_processed_frame(sample_rate);
            let (vhl, vhr, duck_gain) = self.vh.next_frame(sample_rate, &self.mixer);
            let (prl, prr) = self.preview.next_frame(sample_rate, &self.mixer);

            let decks_l = (al * gain_a + bl * gain_b) * duck_gain;
            let decks_r = (ar * gain_a + br * gain_b) * duck_gain;

            let ml_main = soft_limit((decks_l + vhl) * master_vol);
            let mr_main = soft_limit((decks_r + vhr) * master_vol);

            self.master_peak_l = (self.master_peak_l * 0.9992).max(ml_main.abs());
            self.master_peak_r = (self.master_peak_r * 0.9992).max(mr_main.abs());
            self.lufs_meter.process_frame(ml_main, mr_main);

            let cl_raw =
                (if pfl_a { al } else { 0.0 } + if pfl_b { bl } else { 0.0 }) * cue_vol + prl;
            let cr_raw =
                (if pfl_a { ar } else { 0.0 } + if pfl_b { br } else { 0.0 }) * cue_vol + prr;
            let cl = soft_limit(cl_raw);
            let cr = soft_limit(cr_raw);

            match routing_mode {
                // MultiChannel Master + Cue (Preview goes strictly to Cue/Headphones)
                1 if channels >= 4 => {
                    frame[m_l_ch] = ml_main;
                    frame[m_r_ch] = mr_main;
                    frame[c_l_ch] = cl;
                    frame[c_r_ch] = cr;
                }
                // Split Mono Master / Cue (Preview goes strictly to Cue channel)
                2 if channels >= 2 => {
                    frame[m_l_ch] = soft_limit((ml_main + mr_main) * 0.5);
                    frame[c_l_ch] = soft_limit((cl + cr) * 0.5);
                }
                // Stereo Master (2ch fallback: mix preview softly so user can still audition)
                _ => {
                    let ml = soft_limit(ml_main + prl);
                    let mr = soft_limit(mr_main + prr);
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
    stream_failed: Arc<AtomicBool>,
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
            preview: PreviewSlot::new(),
            vh: VhSamplerState::new(),
            lufs_meter: LiveLufsMeter::new(initial_sr),
            mixer: Arc::clone(&mixer),
            master_peak_l: 0.0,
            master_peak_r: 0.0,
        }));

        let mut engine = Self {
            deck_a,
            deck_b,
            mixer,
            cb_state,
            stream_failed: Arc::new(AtomicBool::new(false)),
            stream: None,
            status: ActiveAudioStatus::default(),
            cached_devices,
        };
        engine.reconfigure(cfg);
        engine
    }

    pub fn load_preview(&self, audio: Arc<TrackAudio>, autoplay: bool) {
        let total = audio.total_frames;
        let sr = audio.sample_rate;
        if let Ok(mut st) = self.cb_state.lock() {
            st.preview.audio = Some(audio);
            st.preview.pos = 0.0;
        }
        self.mixer.preview_total_frames.store(total, Ordering::Release);
        self.mixer.preview_sr.store(sr, Ordering::Release);
        self.mixer.preview_pos_frames.store(0, Ordering::Release);
        self.mixer.preview_playing.store(autoplay, Ordering::Release);
    }

    pub fn seek_preview_fraction(&self, frac: f32) {
        let total = self.mixer.preview_total_frames.load(Ordering::Acquire);
        let target = ((total as f64) * (frac.clamp(0.0, 1.0) as f64)) as u64;
        if let Ok(mut st) = self.cb_state.lock() {
            st.preview.pos = target as f64;
        }
        self.mixer.preview_pos_frames.store(target, Ordering::Release);
    }

    pub fn toggle_preview_play(&self) {
        let has_audio = self.mixer.preview_total_frames.load(Ordering::Acquire) > 0;
        if !has_audio {
            return;
        }
        let prev = self.mixer.preview_playing.load(Ordering::Acquire);
        self.mixer.preview_playing.store(!prev, Ordering::Release);
    }

    pub fn stop_preview(&self) {
        self.mixer.preview_playing.store(false, Ordering::Release);
        if let Ok(mut st) = self.cb_state.lock() {
            st.preview.pos = 0.0;
        }
        self.mixer.preview_pos_frames.store(0, Ordering::Release);
    }

    pub fn load_vh_pad(&self, index: usize, audio: Arc<TrackAudio>, gain: f32) {
        if index >= VH_PAD_COUNT {
            return;
        }
        if let Ok(mut st) = self.cb_state.lock() {
            st.vh.pads[index].audio = Some(audio);
            st.vh.pads[index].pos = None;
            st.vh.pads[index].gain = gain.clamp(0.1, 2.0);
        }
    }

    pub fn clear_vh_pad(&self, index: usize) {
        if index >= VH_PAD_COUNT {
            return;
        }
        if let Ok(mut st) = self.cb_state.lock() {
            st.vh.pads[index].audio = None;
            st.vh.pads[index].pos = None;
        }
    }

    pub fn trigger_vh_pad(&self, index: usize) -> bool {
        if index >= VH_PAD_COUNT {
            return false;
        }
        if let Ok(mut st) = self.cb_state.lock()
            && st.vh.pads[index].audio.is_some()
        {
            st.vh.pads[index].pos = Some(0.0);
            return true;
        }
        false
    }

    pub fn stop_all_vh(&self) {
        if let Ok(mut st) = self.cb_state.lock() {
            for pad in &mut st.vh.pads {
                pad.pos = None;
            }
        }
        self.mixer.vh_active_mask.store(0, Ordering::Release);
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
