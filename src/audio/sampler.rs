//! Motor polifônico de Sampler em RAM para "Carimbo ao Vivo" (vinhetas, buzinas, drops e loops).
//!
//! Os samples são pré-decodificados em `PCM i16` estéreo (máx. 60 s cada) para disparo instantâneo
//! (< 5 ms) sem ler HD durante o show e com baixo uso de memória.

use crate::audio::fx::db_to_lin;
use crossbeam_channel::{Receiver, Sender, unbounded};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

pub const SAMPLER_BANKS: usize = 4;
pub const PADS_PER_BANK: usize = 8;
pub const TOTAL_SAMPLER_PADS: usize = SAMPLER_BANKS * PADS_PER_BANK;
pub const MAX_SAMPLER_VOICES: usize = 12;
pub const MAX_SAMPLE_SECS: f64 = 60.0;
pub const SAMPLE_PEAK_BUCKETS: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PadTriggerMode {
    OneShot,
    Hold,
    Toggle,
    Loop,
}

impl PadTriggerMode {
    pub fn label_pt(self) -> &'static str {
        match self {
            Self::OneShot => "ONE-SHOT",
            Self::Hold => "HOLD",
            Self::Toggle => "TOGGLE",
            Self::Loop => "LOOP",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::OneShot => "1-SHOT",
            Self::Hold => "HOLD",
            Self::Toggle => "TOGGLE",
            Self::Loop => "LOOP",
        }
    }
}

fn default_trim_end() -> f32 {
    1.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SamplePadConfig {
    pub name: String,
    #[serde(default)]
    pub file_path: Option<String>,
    #[serde(default)]
    pub color_idx: u8,
    #[serde(default = "default_trigger_mode")]
    pub trigger_mode: PadTriggerMode,
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default)]
    pub trim_start: f32,
    #[serde(default = "default_trim_end")]
    pub trim_end: f32,
    #[serde(default)]
    pub mute_group: u8,
    #[serde(default)]
    pub duck_music: bool,
    #[serde(default)]
    pub pfl_cue: bool,
}

fn default_trigger_mode() -> PadTriggerMode {
    PadTriggerMode::OneShot
}

impl SamplePadConfig {
    pub fn new_default(name: &str, color_idx: u8, mode: PadTriggerMode) -> Self {
        Self {
            name: name.to_string(),
            file_path: None,
            color_idx,
            trigger_mode: mode,
            gain_db: 0.0,
            trim_start: 0.0,
            trim_end: 1.0,
            mute_group: 0,
            duck_music: false,
            pfl_cue: false,
        }
    }
}

fn default_bank_names() -> [String; SAMPLER_BANKS] {
    [
        "Vinhetas".to_string(),
        "Efeitos DJ".to_string(),
        "Vozes & Drops".to_string(),
        "Bases / Loops".to_string(),
    ]
}

fn default_one() -> f32 {
    1.0
}

fn default_duck_db() -> f32 {
    6.0
}

fn default_pads() -> Vec<SamplePadConfig> {
    let presets: [(&str, u8, PadTriggerMode); PADS_PER_BANK] = [
        ("AIRHORN", 0, PadTriggerMode::OneShot),
        ("VINHETA DJ", 0, PadTriggerMode::OneShot),
        ("SIRENE", 2, PadTriggerMode::Hold),
        ("RISADA", 3, PadTriggerMode::OneShot),
        ("LASER FX", 4, PadTriggerMode::OneShot),
        ("APLAUSOS", 0, PadTriggerMode::Toggle),
        ("SUB DROP", 3, PadTriggerMode::OneShot),
        ("CARIMBO SHOW", 1, PadTriggerMode::OneShot),
    ];
    let mut pads = Vec::with_capacity(TOTAL_SAMPLER_PADS);
    for bank in 0..SAMPLER_BANKS {
        for (i, &(label, color, mode)) in presets.iter().enumerate() {
            if bank == 0 {
                pads.push(SamplePadConfig::new_default(label, color, mode));
            } else {
                pads.push(SamplePadConfig::new_default(
                    &format!("PAD {}-{}", (b'A' + bank as u8) as char, i + 1),
                    ((bank + i) % 6) as u8,
                    PadTriggerMode::OneShot,
                ));
            }
        }
    }
    pads
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SamplerConfig {
    #[serde(default)]
    pub active_bank: usize,
    #[serde(default = "default_one")]
    pub master_volume: f32,
    #[serde(default)]
    pub duck_enabled: bool,
    #[serde(default = "default_duck_db")]
    pub duck_db: f32,
    #[serde(default = "default_bank_names")]
    pub bank_names: [String; SAMPLER_BANKS],
    #[serde(default = "default_pads")]
    pub pads: Vec<SamplePadConfig>,
}

impl Default for SamplerConfig {
    fn default() -> Self {
        Self {
            active_bank: 0,
            master_volume: 1.0,
            duck_enabled: false,
            duck_db: 6.0,
            bank_names: default_bank_names(),
            pads: default_pads(),
        }
    }
}

impl SamplerConfig {
    pub fn ensure_valid(&mut self) {
        if self.active_bank >= SAMPLER_BANKS {
            self.active_bank = 0;
        }
        self.master_volume = self.master_volume.clamp(0.0, 1.5);
        self.duck_db = self.duck_db.clamp(2.0, 18.0);
        if self.pads.len() < TOTAL_SAMPLER_PADS {
            let defaults = default_pads();
            for i in self.pads.len()..TOTAL_SAMPLER_PADS {
                self.pads.push(defaults[i].clone());
            }
        } else if self.pads.len() > TOTAL_SAMPLER_PADS {
            self.pads.truncate(TOTAL_SAMPLER_PADS);
        }
        for p in &mut self.pads {
            p.trim_start = p.trim_start.clamp(0.0, 0.96);
            p.trim_end = p.trim_end.clamp(p.trim_start + 0.02, 1.0);
            p.gain_db = p.gain_db.clamp(-12.0, 6.0);
            p.mute_group = p.mute_group.min(4);
        }
    }
}

/// Áudio de sample residente em RAM (PCM `i16` estéreo intercalado).
#[derive(Clone, Debug)]
pub struct SampleAudio {
    pub pcm_i16: Vec<i16>,
    pub sample_rate: u32,
    pub total_frames: usize,
    pub waveform_peaks: Vec<u8>,
}

impl SampleAudio {
    pub fn from_stereo_i16(mut pcm_i16: Vec<i16>, sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000);
        let max_samples = ((sr as f64 * MAX_SAMPLE_SECS) as usize) * 2;
        if pcm_i16.len() > max_samples {
            pcm_i16.truncate(max_samples);
        }
        if !pcm_i16.len().is_multiple_of(2) {
            pcm_i16.pop();
        }
        let total_frames = pcm_i16.len() / 2;
        let waveform_peaks = crate::audio::decode::compute_waveform_peaks(&pcm_i16, SAMPLE_PEAK_BUCKETS);
        Self {
            pcm_i16,
            sample_rate: sr,
            total_frames,
            waveform_peaks,
        }
    }

    pub fn duration_secs(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.total_frames as f64 / self.sample_rate as f64
        }
    }

    /// Detecta automaticamente início e fim úteis acima de ~`-42 dBFS` para eliminar silêncio inicial/final.
    pub fn auto_trim_silence(&self) -> (f32, f32) {
        if self.total_frames < 16 {
            return (0.0, 1.0);
        }
        let threshold: i32 = 260; // ~ -42 dBFS em i16
        let mut first = 0usize;
        let mut found_first = false;
        for f in 0..self.total_frames {
            let l = (self.pcm_i16[f * 2] as i32).abs();
            let r = (self.pcm_i16[f * 2 + 1] as i32).abs();
            if l.max(r) >= threshold {
                first = f;
                found_first = true;
                break;
            }
        }
        if !found_first {
            return (0.0, 1.0);
        }
        let mut last = self.total_frames - 1;
        for f in (first..self.total_frames).rev() {
            let l = (self.pcm_i16[f * 2] as i32).abs();
            let r = (self.pcm_i16[f * 2 + 1] as i32).abs();
            if l.max(r) >= threshold {
                last = f;
                break;
            }
        }
        let start = (first as f32 / self.total_frames as f32).clamp(0.0, 0.95);
        let end = ((last + 1) as f32 / self.total_frames as f32).clamp(start + 0.02, 1.0);
        (start, end)
    }
}

pub enum SamplerCommand {
    SetPadAudio {
        pad_idx: usize,
        audio: Option<Arc<SampleAudio>>,
    },
    UpdatePadParams {
        pad_idx: usize,
        mode: PadTriggerMode,
        gain_db: f32,
        trim_start: f32,
        trim_end: f32,
        mute_group: u8,
        duck_music: bool,
        pfl_cue: bool,
    },
    PressPad(usize),
    ReleasePad(usize),
    StopPad(usize),
    StopAll,
}

pub struct SamplerShared {
    pub master_vol_bits: AtomicU32,
    pub duck_global: AtomicBool,
    pub duck_db_bits: AtomicU32,
    pub peak_l_bits: AtomicU32,
    pub peak_r_bits: AtomicU32,
    pub pad_active: [AtomicBool; TOTAL_SAMPLER_PADS],
    pub pad_progress_bits: [AtomicU32; TOTAL_SAMPLER_PADS],
    pub pad_loaded: [AtomicBool; TOTAL_SAMPLER_PADS],
}

impl SamplerShared {
    pub fn new(cfg: &SamplerConfig) -> Self {
        Self {
            master_vol_bits: AtomicU32::new(cfg.master_volume.clamp(0.0, 1.5).to_bits()),
            duck_global: AtomicBool::new(cfg.duck_enabled),
            duck_db_bits: AtomicU32::new(cfg.duck_db.clamp(2.0, 18.0).to_bits()),
            peak_l_bits: AtomicU32::new(0.0_f32.to_bits()),
            peak_r_bits: AtomicU32::new(0.0_f32.to_bits()),
            pad_active: std::array::from_fn(|_| AtomicBool::new(false)),
            pad_progress_bits: std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits())),
            pad_loaded: std::array::from_fn(|_| AtomicBool::new(false)),
        }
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
    pub fn duck_db(&self) -> f32 {
        f32::from_bits(self.duck_db_bits.load(Ordering::Relaxed)).clamp(2.0, 18.0)
    }

    #[inline]
    pub fn peaks(&self) -> (f32, f32) {
        (
            f32::from_bits(self.peak_l_bits.load(Ordering::Relaxed)),
            f32::from_bits(self.peak_r_bits.load(Ordering::Relaxed)),
        )
    }

    #[inline]
    pub fn is_pad_active(&self, pad_idx: usize) -> bool {
        pad_idx < TOTAL_SAMPLER_PADS && self.pad_active[pad_idx].load(Ordering::Relaxed)
    }

    #[inline]
    pub fn is_pad_loaded(&self, pad_idx: usize) -> bool {
        pad_idx < TOTAL_SAMPLER_PADS && self.pad_loaded[pad_idx].load(Ordering::Relaxed)
    }

    #[inline]
    pub fn pad_progress(&self, pad_idx: usize) -> f32 {
        if pad_idx >= TOTAL_SAMPLER_PADS {
            return 0.0;
        }
        f32::from_bits(self.pad_progress_bits[pad_idx].load(Ordering::Relaxed)).clamp(0.0, 1.0)
    }

    pub fn any_active(&self) -> bool {
        self.pad_active.iter().any(|a| a.load(Ordering::Relaxed))
    }
}

#[derive(Clone)]
struct PadSlotMeta {
    audio: Option<Arc<SampleAudio>>,
    mode: PadTriggerMode,
    gain_lin: f32,
    trim_start: f32,
    trim_end: f32,
    mute_group: u8,
    duck_music: bool,
    pfl_cue: bool,
}

impl Default for PadSlotMeta {
    fn default() -> Self {
        Self {
            audio: None,
            mode: PadTriggerMode::OneShot,
            gain_lin: 1.0,
            trim_start: 0.0,
            trim_end: 1.0,
            mute_group: 0,
            duck_music: false,
            pfl_cue: false,
        }
    }
}

struct SamplerVoice {
    active: bool,
    pad_idx: usize,
    mute_group: u8,
    looping: bool,
    duck_music: bool,
    pfl_cue: bool,
    gain_lin: f32,
    audio: Option<Arc<SampleAudio>>,
    pos_frames: f64,
    start_frame: f64,
    end_frame: f64,
    fading_out: bool,
    fade_gain: f32,
}

impl Default for SamplerVoice {
    fn default() -> Self {
        Self {
            active: false,
            pad_idx: 0,
            mute_group: 0,
            looping: false,
            duck_music: false,
            pfl_cue: false,
            gain_lin: 1.0,
            audio: None,
            pos_frames: 0.0,
            start_frame: 0.0,
            end_frame: 0.0,
            fading_out: false,
            fade_gain: 1.0,
        }
    }
}

pub struct SamplerSlot {
    shared: Arc<SamplerShared>,
    cmd_rx: Receiver<SamplerCommand>,
    pads: [PadSlotMeta; TOTAL_SAMPLER_PADS],
    voices: [SamplerVoice; MAX_SAMPLER_VOICES],
    peak_l: f32,
    peak_r: f32,
    age_counter: u64,
    voice_age: [u64; MAX_SAMPLER_VOICES],
}

impl SamplerSlot {
    pub fn new(shared: Arc<SamplerShared>, cmd_rx: Receiver<SamplerCommand>, cfg: &SamplerConfig) -> Self {
        let pads = std::array::from_fn(|i| {
            if let Some(p) = cfg.pads.get(i) {
                PadSlotMeta {
                    audio: None,
                    mode: p.trigger_mode,
                    gain_lin: db_to_lin(p.gain_db),
                    trim_start: p.trim_start.clamp(0.0, 0.96),
                    trim_end: p.trim_end.clamp(0.02, 1.0),
                    mute_group: p.mute_group.min(4),
                    duck_music: p.duck_music,
                    pfl_cue: p.pfl_cue,
                }
            } else {
                PadSlotMeta::default()
            }
        });
        Self {
            shared,
            cmd_rx,
            pads,
            voices: std::array::from_fn(|_| SamplerVoice::default()),
            peak_l: 0.0,
            peak_r: 0.0,
            age_counter: 0,
            voice_age: [0; MAX_SAMPLER_VOICES],
        }
    }

    pub fn prepare_block(&mut self) {
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            match cmd {
                SamplerCommand::SetPadAudio { pad_idx, audio } => {
                    if pad_idx < TOTAL_SAMPLER_PADS {
                        // Interrompe vozes antigas desse pad antes de trocar o Arc
                        for v in &mut self.voices {
                            if v.active && v.pad_idx == pad_idx {
                                v.active = false;
                                v.audio = None;
                            }
                        }
                        let loaded = audio.is_some();
                        self.pads[pad_idx].audio = audio;
                        self.shared.pad_loaded[pad_idx].store(loaded, Ordering::Relaxed);
                        self.shared.pad_active[pad_idx].store(false, Ordering::Relaxed);
                        self.shared.pad_progress_bits[pad_idx]
                            .store(0.0_f32.to_bits(), Ordering::Relaxed);
                    }
                }
                SamplerCommand::UpdatePadParams {
                    pad_idx,
                    mode,
                    gain_db,
                    trim_start,
                    trim_end,
                    mute_group,
                    duck_music,
                    pfl_cue,
                } => {
                    if pad_idx < TOTAL_SAMPLER_PADS {
                        let ts = trim_start.clamp(0.0, 0.96);
                        let te = trim_end.clamp(ts + 0.02, 1.0);
                        let meta = &mut self.pads[pad_idx];
                        meta.mode = mode;
                        meta.gain_lin = db_to_lin(gain_db);
                        meta.trim_start = ts;
                        meta.trim_end = te;
                        meta.mute_group = mute_group.min(4);
                        meta.duck_music = duck_music;
                        meta.pfl_cue = pfl_cue;
                        // Atualiza vozes ativas desse pad em tempo real
                        for v in &mut self.voices {
                            if v.active && v.pad_idx == pad_idx {
                                v.gain_lin = meta.gain_lin;
                                v.mute_group = meta.mute_group;
                                v.duck_music = meta.duck_music;
                                v.pfl_cue = meta.pfl_cue;
                                v.looping = meta.mode == PadTriggerMode::Loop;
                                if let Some(a) = &v.audio {
                                    let tf = a.total_frames as f64;
                                    v.start_frame = (meta.trim_start as f64 * tf).max(0.0);
                                    v.end_frame = (meta.trim_end as f64 * tf).max(v.start_frame + 1.0);
                                }
                            }
                        }
                    }
                }
                SamplerCommand::PressPad(pad_idx) => self.handle_press(pad_idx),
                SamplerCommand::ReleasePad(pad_idx) => self.handle_release(pad_idx),
                SamplerCommand::StopPad(pad_idx) => {
                    for v in &mut self.voices {
                        if v.active && v.pad_idx == pad_idx {
                            v.fading_out = true;
                        }
                    }
                }
                SamplerCommand::StopAll => {
                    for v in &mut self.voices {
                        if v.active {
                            v.fading_out = true;
                        }
                    }
                }
            }
        }
    }

    fn handle_press(&mut self, pad_idx: usize) {
        if pad_idx >= TOTAL_SAMPLER_PADS {
            return;
        }
        let meta = &self.pads[pad_idx];
        let Some(audio) = meta.audio.as_ref().cloned() else {
            return;
        };
        if audio.total_frames == 0 {
            return;
        }

        // Para Toggle / Loop, apertar enquanto ativo desliga suavemente
        if matches!(meta.mode, PadTriggerMode::Toggle | PadTriggerMode::Loop) {
            let mut stopped_any = false;
            for v in &mut self.voices {
                if v.active && !v.fading_out && v.pad_idx == pad_idx {
                    v.fading_out = true;
                    stopped_any = true;
                }
            }
            if stopped_any {
                return;
            }
        }

        // Mute group: corta suavemente outras vozes do mesmo grupo
        if meta.mute_group > 0 {
            for v in &mut self.voices {
                if v.active && v.mute_group == meta.mute_group {
                    v.fading_out = true;
                }
            }
        }

        // Escolhe slot livre ou rouba a voz mais antiga
        let slot_idx = self
            .voices
            .iter()
            .position(|v| !v.active)
            .unwrap_or_else(|| {
                self.voice_age
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, age)| *age)
                    .map(|(i, _)| i)
                    .unwrap_or(0)
            });

        let tf = audio.total_frames as f64;
        let start_frame = (meta.trim_start.clamp(0.0, 0.96) as f64 * tf).min(tf - 1.0);
        let end_frame = (meta.trim_end.clamp(0.02, 1.0) as f64 * tf)
            .max(start_frame + 1.0)
            .min(tf);

        self.age_counter = self.age_counter.wrapping_add(1);
        self.voice_age[slot_idx] = self.age_counter;
        self.voices[slot_idx] = SamplerVoice {
            active: true,
            pad_idx,
            mute_group: meta.mute_group,
            looping: meta.mode == PadTriggerMode::Loop,
            duck_music: meta.duck_music,
            pfl_cue: meta.pfl_cue,
            gain_lin: meta.gain_lin,
            audio: Some(audio),
            pos_frames: start_frame,
            start_frame,
            end_frame,
            fading_out: false,
            fade_gain: 1.0,
        };
    }

    fn handle_release(&mut self, pad_idx: usize) {
        if pad_idx >= TOTAL_SAMPLER_PADS {
            return;
        }
        if self.pads[pad_idx].mode != PadTriggerMode::Hold {
            return;
        }
        for v in &mut self.voices {
            if v.active && v.pad_idx == pad_idx {
                v.fading_out = true;
            }
        }
    }

    /// Renderiza 1 frame do Sampler. Retorna `(out_l, out_r, pfl_l, pfl_r, duck_triggered)`.
    #[inline]
    pub fn next_frame(&mut self, output_sr: u32, peak_decay: f32) -> (f32, f32, f32, f32, bool) {
        let out_sr = output_sr.max(32_000) as f64;
        let master_vol = self.shared.master_vol();
        let duck_global = self.shared.duck_global.load(Ordering::Relaxed);
        let fade_step = 1.0 / 96.0_f32;
        const INV_I16: f32 = 1.0 / 32768.0;

        let mut sum_l = 0.0f32;
        let mut sum_r = 0.0f32;
        let mut pfl_l = 0.0f32;
        let mut pfl_r = 0.0f32;
        let mut duck_triggered = false;

        for v in &mut self.voices {
            if !v.active {
                continue;
            }
            let Some(audio) = &v.audio else {
                v.active = false;
                continue;
            };
            if v.pos_frames >= v.end_frame - 1.0 {
                if v.looping && !v.fading_out {
                    v.pos_frames = v.start_frame;
                } else {
                    v.active = false;
                    v.audio = None;
                    continue;
                }
            }

            let idx0 = (v.pos_frames.floor() as usize).min(audio.total_frames.saturating_sub(1));
            let idx1 = (idx0 + 1).min(audio.total_frames.saturating_sub(1));
            let frac = (v.pos_frames - idx0 as f64) as f32;

            let l0 = audio.pcm_i16[idx0 * 2] as f32 * INV_I16;
            let r0 = audio.pcm_i16[idx0 * 2 + 1] as f32 * INV_I16;
            let l1 = audio.pcm_i16[idx1 * 2] as f32 * INV_I16;
            let r1 = audio.pcm_i16[idx1 * 2 + 1] as f32 * INV_I16;

            let sl = (l0 + (l1 - l0) * frac) * v.gain_lin * v.fade_gain;
            let sr = (r0 + (r1 - r0) * frac) * v.gain_lin * v.fade_gain;

            if v.pfl_cue {
                pfl_l += sl;
                pfl_r += sr;
            } else {
                sum_l += sl;
                sum_r += sr;
            }
            if (v.duck_music || duck_global) && !v.pfl_cue && !v.fading_out {
                duck_triggered = true;
            }

            v.pos_frames += audio.sample_rate as f64 / out_sr;

            if v.fading_out {
                v.fade_gain -= fade_step;
                if v.fade_gain <= 0.0 {
                    v.active = false;
                    v.audio = None;
                }
            }
        }

        let out_l = sum_l * master_vol;
        let out_r = sum_r * master_vol;
        self.peak_l = (self.peak_l * peak_decay).max(out_l.abs().min(1.5));
        self.peak_r = (self.peak_r * peak_decay).max(out_r.abs().min(1.5));
        if self.peak_l < 1e-6 {
            self.peak_l = 0.0;
        }
        if self.peak_r < 1e-6 {
            self.peak_r = 0.0;
        }
        (out_l, out_r, pfl_l, pfl_r, duck_triggered)
    }

    pub fn flush_telemetry(&self) {
        self.shared
            .peak_l_bits
            .store(self.peak_l.to_bits(), Ordering::Relaxed);
        self.shared
            .peak_r_bits
            .store(self.peak_r.to_bits(), Ordering::Relaxed);

        let mut active_mask = [false; TOTAL_SAMPLER_PADS];
        let mut progress = [0.0f32; TOTAL_SAMPLER_PADS];
        for v in &self.voices {
            if v.active && v.pad_idx < TOTAL_SAMPLER_PADS {
                active_mask[v.pad_idx] = true;
                let span = (v.end_frame - v.start_frame).max(1.0);
                let p = ((v.pos_frames - v.start_frame) / span).clamp(0.0, 1.0) as f32;
                if p > progress[v.pad_idx] {
                    progress[v.pad_idx] = p;
                }
            }
        }
        for i in 0..TOTAL_SAMPLER_PADS {
            self.shared.pad_active[i].store(active_mask[i], Ordering::Relaxed);
            self.shared.pad_progress_bits[i]
                .store(progress[i].to_bits(), Ordering::Relaxed);
        }
    }
}

pub struct SamplerHandle {
    pub shared: Arc<SamplerShared>,
    cmd_tx: Sender<SamplerCommand>,
}

impl SamplerHandle {
    pub fn spawn(cfg: &SamplerConfig) -> (Self, SamplerSlot) {
        let shared = Arc::new(SamplerShared::new(cfg));
        let (cmd_tx, cmd_rx) = unbounded();
        let slot = SamplerSlot::new(Arc::clone(&shared), cmd_rx, cfg);
        (Self { shared, cmd_tx }, slot)
    }

    pub fn press_pad(&self, pad_idx: usize) {
        let _ = self.cmd_tx.send(SamplerCommand::PressPad(pad_idx));
    }

    pub fn release_pad(&self, pad_idx: usize) {
        let _ = self.cmd_tx.send(SamplerCommand::ReleasePad(pad_idx));
    }

    #[allow(dead_code)]
    pub fn stop_pad(&self, pad_idx: usize) {
        let _ = self.cmd_tx.send(SamplerCommand::StopPad(pad_idx));
    }

    pub fn stop_all(&self) {
        let _ = self.cmd_tx.send(SamplerCommand::StopAll);
    }

    pub fn set_pad_audio(&self, pad_idx: usize, audio: Option<Arc<SampleAudio>>) {
        let _ = self
            .cmd_tx
            .send(SamplerCommand::SetPadAudio { pad_idx, audio });
    }

    pub fn sync_pad_config(&self, pad_idx: usize, cfg: &SamplePadConfig) {
        let _ = self.cmd_tx.send(SamplerCommand::UpdatePadParams {
            pad_idx,
            mode: cfg.trigger_mode,
            gain_db: cfg.gain_db,
            trim_start: cfg.trim_start,
            trim_end: cfg.trim_end,
            mute_group: cfg.mute_group,
            duck_music: cfg.duck_music,
            pfl_cue: cfg.pfl_cue,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_sine_sample(sr: u32, frames: usize, amp: f32) -> Arc<SampleAudio> {
        let mut pcm = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = ((std::f64::consts::TAU * 440.0 * i as f64 / sr as f64).sin() * amp as f64 * 32767.0)
                .round() as i16;
            pcm.push(s);
            pcm.push(s);
        }
        Arc::new(SampleAudio::from_stereo_i16(pcm, sr))
    }

    #[test]
    fn test_sampler_oneshot_retrigger_and_progress() {
        let cfg = SamplerConfig::default();
        let (handle, mut slot) = SamplerHandle::spawn(&cfg);
        handle.set_pad_audio(0, Some(make_sine_sample(48_000, 4800, 0.7)));
        handle.press_pad(0);
        slot.prepare_block();

        let mut max_out = 0.0f32;
        for _ in 0..1000 {
            let (l, _, _, _, _) = slot.next_frame(48_000, 0.999);
            max_out = max_out.max(l.abs());
        }
        slot.flush_telemetry();
        assert!(max_out > 0.3, "expected audible sample output, got {max_out}");
        assert!(handle.shared.is_pad_active(0));
        assert!(handle.shared.pad_progress(0) > 0.1);
    }

    #[test]
    fn test_sampler_hold_stops_on_release_smoothly() {
        let mut cfg = SamplerConfig::default();
        cfg.pads[2].trigger_mode = PadTriggerMode::Hold;
        let (handle, mut slot) = SamplerHandle::spawn(&cfg);
        handle.set_pad_audio(2, Some(make_sine_sample(48_000, 24_000, 0.6)));
        handle.press_pad(2);
        slot.prepare_block();
        for _ in 0..100 {
            slot.next_frame(48_000, 0.999);
        }
        handle.release_pad(2);
        slot.prepare_block();
        let (first_l, _, _, _, _) = slot.next_frame(48_000, 0.999);
        for _ in 0..120 {
            slot.next_frame(48_000, 0.999);
        }
        let (after_l, _, _, _, _) = slot.next_frame(48_000, 0.999);
        slot.flush_telemetry();
        assert!(first_l.abs() > 0.0 || after_l.abs() < 1e-6);
        assert!(after_l.abs() < 1e-6, "expected silence after hold fade-out");
        assert!(!handle.shared.is_pad_active(2));
    }

    #[test]
    fn test_sampler_mute_group_chokes_same_group_only() {
        let mut cfg = SamplerConfig::default();
        cfg.pads[0].mute_group = 1;
        cfg.pads[1].mute_group = 1;
        cfg.pads[3].mute_group = 2;
        let (handle, mut slot) = SamplerHandle::spawn(&cfg);
        let sample = make_sine_sample(48_000, 12_000, 0.5);
        handle.set_pad_audio(0, Some(Arc::clone(&sample)));
        handle.set_pad_audio(1, Some(Arc::clone(&sample)));
        handle.set_pad_audio(3, Some(Arc::clone(&sample)));

        handle.press_pad(0);
        handle.press_pad(3);
        slot.prepare_block();
        handle.press_pad(1); // deve cortar pad 0 (grupo 1), mantendo pad 3 (grupo 2)
        slot.prepare_block();
        for _ in 0..150 {
            slot.next_frame(48_000, 0.999);
        }
        slot.flush_telemetry();
        assert!(!handle.shared.is_pad_active(0), "pad 0 should be choked by pad 1");
        assert!(handle.shared.is_pad_active(1));
        assert!(handle.shared.is_pad_active(3), "pad 3 (group 2) must stay active");
    }

    #[test]
    fn test_sampler_trim_start_skips_initial_silence() {
        let sr = 48_000u32;
        let mut pcm = vec![0i16; 2000 * 2]; // 2000 frames de silêncio
        for i in 0..2000 {
            let s = ((std::f64::consts::TAU * 500.0 * i as f64 / sr as f64).sin() * 20_000.0) as i16;
            pcm.push(s);
            pcm.push(s);
        }
        let audio = Arc::new(SampleAudio::from_stereo_i16(pcm, sr));
        let (auto_in, auto_out) = audio.auto_trim_silence();
        assert!(auto_in > 0.45 && auto_out > 0.95, "trim=({auto_in}, {auto_out})");

        let mut cfg = SamplerConfig::default();
        cfg.pads[0].trim_start = auto_in;
        cfg.pads[0].trim_end = auto_out;
        let (handle, mut slot) = SamplerHandle::spawn(&cfg);
        handle.set_pad_audio(0, Some(audio));
        handle.press_pad(0);
        slot.prepare_block();
        let mut peak = 0.0f32;
        for _ in 0..64 {
            let (l, _, _, _, _) = slot.next_frame(sr, 0.999);
            peak = peak.max(l.abs());
        }
        assert!(peak > 0.2, "expected immediate audio after trim_start, got {peak}");
    }
}
