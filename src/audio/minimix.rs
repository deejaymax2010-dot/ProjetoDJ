//! Motor do Mini Mix (Behringer FLOW 8 — 10 IN x 4 OUT) + Rack de FX individual por canal
//! e processador leve de FX para os Decks A/B.
//!
//! Segurança de palco: `USB IN 9/10` (Main Mix L/R da FLOW 8) é **sempre bloqueado/mutado** do
//! barramento Master para impedir loopback/microfonia digital infinita.

use crate::audio::fx::{
    ChannelEq4Band, DelaySyncDiv, DjFilterFx, FeedbackNotch, FeedbackSuppressor, FlangerFx,
    MAX_AFB_NOTCHES, NoiseGate, ReverbType, StereoDelay, StereoReverb, TelephoneFx, TelephoneMode,
    VocalCompressor, db_to_lin,
};
use crossbeam_channel::{Receiver, Sender, unbounded};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};

pub const MAX_LIVE_IN_CHANNELS: usize = 10;
pub const MINIMIX_STRIPS: usize = 8;

/// Um frame de áudio capturado da interface Full-Duplex (ex.: FLOW 8 USB IN 1..10).
#[derive(Clone, Copy, Debug)]
pub struct LiveInputFrame {
    pub samples: [f32; MAX_LIVE_IN_CHANNELS],
    pub valid_channels: u8,
}

impl Default for LiveInputFrame {
    fn default() -> Self {
        Self {
            samples: [0.0; MAX_LIVE_IN_CHANNELS],
            valid_channels: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelRouteMode {
    /// Fader físico da mesa zerado (`-∞`); o RustDJ aplica EQ/Telefone/Comp/Reverb/Delay e devolve 100% no PA.
    Insert,
    /// Fader físico da mesa aberto (~1 ms direto); o RustDJ devolve **somente a cauda de Reverb/Delay**.
    WetOnly,
}

impl ChannelRouteMode {
    pub fn label_short(self) -> &'static str {
        match self {
            Self::Insert => "INSERT",
            Self::WetOnly => "WET",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelPreset {
    Flat,
    VozShow,
    VozTelefone,
    Megafone,
    Locutor,
    EchoThrow,
}

impl ChannelPreset {
    pub const ALL: &'static [Self] = &[
        Self::Flat,
        Self::VozShow,
        Self::VozTelefone,
        Self::Megafone,
        Self::Locutor,
        Self::EchoThrow,
    ];

    pub fn label_pt(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::VozShow => "Voz Show",
            Self::VozTelefone => "Voz Telefone",
            Self::Megafone => "Megafone",
            Self::Locutor => "Locutor",
            Self::EchoThrow => "Echo Throw",
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_hpf_hz() -> f32 {
    80.0
}
fn default_gate_thresh() -> f32 {
    -46.0
}
fn default_phone_mix() -> f32 {
    1.0
}
fn default_phone_drive() -> f32 {
    0.35
}
fn default_comp_thresh() -> f32 {
    -18.0
}
fn default_comp_ratio() -> f32 {
    3.5
}
fn default_comp_makeup() -> f32 {
    3.0
}
fn default_rev_decay() -> f32 {
    0.58
}
fn default_rev_damp() -> f32 {
    0.38
}
fn default_rev_pd() -> f32 {
    18.0
}
fn default_rev_mix() -> f32 {
    0.26
}
fn default_dly_ms() -> f32 {
    320.0
}
fn default_dly_fb() -> f32 {
    0.38
}
fn default_dly_mix() -> f32 {
    0.28
}
fn default_duck_atten() -> f32 {
    8.0
}
fn default_duck_thresh() -> f32 {
    -30.0
}
fn default_duck_rel() -> f32 {
    450.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MiniMixChannelConfig {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub stereo_link_next: bool,
    #[serde(default = "default_route_mode")]
    pub route_mode: ChannelRouteMode,
    #[serde(default)]
    pub trim_db: f32,
    #[serde(default)]
    pub fader_db: f32,
    #[serde(default)]
    pub pan: f32,
    #[serde(default)]
    pub phase_invert: bool,
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub solo: bool,
    #[serde(default)]
    pub pfl: bool,
    #[serde(default)]
    pub fx_bypass: bool,

    #[serde(default = "default_true")]
    pub hpf_enabled: bool,
    #[serde(default = "default_hpf_hz")]
    pub hpf_hz: f32,
    #[serde(default)]
    pub gate_enabled: bool,
    #[serde(default = "default_gate_thresh")]
    pub gate_thresh_db: f32,

    #[serde(default)]
    pub eq_low_db: f32,
    #[serde(default)]
    pub eq_low_mid_db: f32,
    #[serde(default)]
    pub eq_high_mid_db: f32,
    #[serde(default)]
    pub eq_high_db: f32,

    #[serde(default)]
    pub phone_enabled: bool,
    /// `0 = Telefone`, `1 = Rádio AM`, `2 = Megafone`.
    #[serde(default)]
    pub phone_mode_idx: u8,
    #[serde(default = "default_phone_mix")]
    pub phone_mix: f32,
    #[serde(default = "default_phone_drive")]
    pub phone_drive: f32,

    #[serde(default)]
    pub comp_enabled: bool,
    #[serde(default = "default_comp_thresh")]
    pub comp_thresh_db: f32,
    #[serde(default = "default_comp_ratio")]
    pub comp_ratio: f32,
    #[serde(default = "default_comp_makeup")]
    pub comp_makeup_db: f32,

    #[serde(default)]
    pub reverb_enabled: bool,
    /// `0 = Room`, `1 = Hall`, `2 = Plate`, `3 = Arena`.
    #[serde(default = "default_rev_type_idx")]
    pub reverb_type_idx: u8,
    #[serde(default = "default_rev_decay")]
    pub reverb_decay: f32,
    #[serde(default = "default_rev_damp")]
    pub reverb_damping: f32,
    #[serde(default = "default_rev_pd")]
    pub reverb_pre_delay_ms: f32,
    #[serde(default = "default_rev_mix")]
    pub reverb_mix: f32,

    #[serde(default)]
    pub delay_enabled: bool,
    /// `0 = Livre`, `1 = 1/8`, `2 = 1/4`, `3 = 3/8·`, `4 = 1/2`.
    #[serde(default = "default_dly_sync_idx")]
    pub delay_sync_idx: u8,
    #[serde(default = "default_dly_ms")]
    pub delay_time_ms: f32,
    #[serde(default = "default_dly_fb")]
    pub delay_feedback: f32,
    #[serde(default = "default_true")]
    pub delay_ping_pong: bool,
    #[serde(default = "default_dly_mix")]
    pub delay_mix: f32,
    #[serde(default)]
    pub delay_echo_hold: bool,

    #[serde(default)]
    pub duck_enabled: bool,
    #[serde(default = "default_duck_atten")]
    pub duck_atten_db: f32,
    #[serde(default = "default_duck_thresh")]
    pub duck_thresh_db: f32,
    #[serde(default = "default_duck_rel")]
    pub duck_release_ms: f32,

    #[serde(default = "default_true")]
    pub afb_eq_enabled: bool,
    #[serde(default)]
    pub afb_learn_enabled: bool,
    #[serde(default = "default_afb_sens")]
    pub afb_sensitivity: u8,
    #[serde(default)]
    pub afb_notches: Vec<FeedbackNotch>,
}

fn default_afb_sens() -> u8 {
    1
}

fn default_route_mode() -> ChannelRouteMode {
    ChannelRouteMode::Insert
}
fn default_rev_type_idx() -> u8 {
    1 // Hall
}
fn default_dly_sync_idx() -> u8 {
    2 // 1/4
}

impl MiniMixChannelConfig {
    pub fn new_default(idx: usize) -> Self {
        let (name, enabled, stereo_link_next, route_mode) = match idx {
            0 => ("MIC 1 VOZ", true, false, ChannelRouteMode::Insert),
            1 => ("MIC 2", true, false, ChannelRouteMode::Insert),
            2 => ("COMBO 3", true, false, ChannelRouteMode::Insert),
            3 => ("COMBO 4", true, false, ChannelRouteMode::Insert),
            4 => ("LINE 5/6", false, true, ChannelRouteMode::Insert),
            5 => ("LINE 6", false, false, ChannelRouteMode::Insert),
            6 => ("LINE 7/8", false, true, ChannelRouteMode::Insert),
            _ => ("LINE 8", false, false, ChannelRouteMode::Insert),
        };
        Self {
            name: name.to_string(),
            enabled,
            stereo_link_next,
            route_mode,
            trim_db: 0.0,
            fader_db: 0.0,
            pan: 0.0,
            phase_invert: false,
            mute: false,
            solo: false,
            pfl: false,
            fx_bypass: false,
            hpf_enabled: idx < 4,
            hpf_hz: 85.0,
            gate_enabled: false,
            gate_thresh_db: -46.0,
            eq_low_db: 0.0,
            eq_low_mid_db: 0.0,
            eq_high_mid_db: 0.0,
            eq_high_db: 0.0,
            phone_enabled: false,
            phone_mode_idx: 0,
            phone_mix: 1.0,
            phone_drive: 0.35,
            comp_enabled: idx == 0,
            comp_thresh_db: -18.0,
            comp_ratio: 3.5,
            comp_makeup_db: 2.5,
            reverb_enabled: false,
            reverb_type_idx: 1,
            reverb_decay: 0.58,
            reverb_damping: 0.38,
            reverb_pre_delay_ms: 18.0,
            reverb_mix: 0.26,
            delay_enabled: false,
            delay_sync_idx: 2,
            delay_time_ms: 320.0,
            delay_feedback: 0.38,
            delay_ping_pong: true,
            delay_mix: 0.28,
            delay_echo_hold: false,
            duck_enabled: false,
            duck_atten_db: 8.0,
            duck_thresh_db: -30.0,
            duck_release_ms: 450.0,
            afb_eq_enabled: true,
            afb_learn_enabled: false,
            afb_sensitivity: 1,
            afb_notches: Vec::new(),
        }
    }

    pub fn phone_mode(&self) -> TelephoneMode {
        TelephoneMode::from_u8(self.phone_mode_idx)
    }

    pub fn reverb_type(&self) -> ReverbType {
        ReverbType::from_u8(self.reverb_type_idx)
    }

    pub fn delay_sync(&self) -> DelaySyncDiv {
        DelaySyncDiv::from_u8(self.delay_sync_idx)
    }

    pub fn apply_preset(&mut self, preset: ChannelPreset) {
        self.fx_bypass = false;
        match preset {
            ChannelPreset::Flat => {
                self.hpf_enabled = false;
                self.gate_enabled = false;
                self.eq_low_db = 0.0;
                self.eq_low_mid_db = 0.0;
                self.eq_high_mid_db = 0.0;
                self.eq_high_db = 0.0;
                self.phone_enabled = false;
                self.comp_enabled = false;
                self.reverb_enabled = false;
                self.delay_enabled = false;
                self.delay_echo_hold = false;
            }
            ChannelPreset::VozShow => {
                self.route_mode = ChannelRouteMode::Insert;
                self.hpf_enabled = true;
                self.hpf_hz = 95.0;
                self.gate_enabled = true;
                self.gate_thresh_db = -44.0;
                self.eq_low_db = -2.0;
                self.eq_low_mid_db = -1.5;
                self.eq_high_mid_db = 3.0;
                self.eq_high_db = 2.5;
                self.phone_enabled = false;
                self.comp_enabled = true;
                self.comp_thresh_db = -18.0;
                self.comp_ratio = 4.0;
                self.comp_makeup_db = 3.5;
                self.reverb_enabled = true;
                self.reverb_type_idx = ReverbType::Hall.as_u8();
                self.reverb_decay = 0.62;
                self.reverb_damping = 0.42;
                self.reverb_pre_delay_ms = 22.0;
                self.reverb_mix = 0.28;
                self.delay_enabled = true;
                self.delay_sync_idx = DelaySyncDiv::Quarter.as_u8();
                self.delay_feedback = 0.34;
                self.delay_ping_pong = true;
                self.delay_mix = 0.22;
                self.delay_echo_hold = false;
            }
            ChannelPreset::VozTelefone => {
                self.route_mode = ChannelRouteMode::Insert;
                self.hpf_enabled = true;
                self.hpf_hz = 120.0;
                self.eq_low_db = -6.0;
                self.eq_low_mid_db = 2.5;
                self.eq_high_mid_db = 5.0;
                self.eq_high_db = -8.0;
                self.phone_enabled = true;
                self.phone_mode_idx = TelephoneMode::Telefone.as_u8();
                self.phone_mix = 1.0;
                self.phone_drive = 0.38;
                self.comp_enabled = true;
                self.comp_thresh_db = -20.0;
                self.comp_ratio = 5.0;
                self.comp_makeup_db = 4.0;
                self.reverb_enabled = false;
                self.delay_enabled = false;
                self.delay_echo_hold = false;
            }
            ChannelPreset::Megafone => {
                self.route_mode = ChannelRouteMode::Insert;
                self.hpf_enabled = true;
                self.hpf_hz = 160.0;
                self.eq_low_db = -8.0;
                self.eq_low_mid_db = 1.5;
                self.eq_high_mid_db = 6.5;
                self.eq_high_db = -4.0;
                self.phone_enabled = true;
                self.phone_mode_idx = TelephoneMode::Megafone.as_u8();
                self.phone_mix = 1.0;
                self.phone_drive = 0.72;
                self.comp_enabled = true;
                self.comp_thresh_db = -22.0;
                self.comp_ratio = 6.0;
                self.comp_makeup_db = 4.5;
                self.reverb_enabled = true;
                self.reverb_type_idx = ReverbType::Arena.as_u8();
                self.reverb_decay = 0.55;
                self.reverb_mix = 0.20;
                self.delay_enabled = true;
                self.delay_sync_idx = DelaySyncDiv::DottedEighth.as_u8();
                self.delay_feedback = 0.42;
                self.delay_mix = 0.26;
                self.delay_echo_hold = false;
            }
            ChannelPreset::Locutor => {
                self.route_mode = ChannelRouteMode::Insert;
                self.hpf_enabled = true;
                self.hpf_hz = 70.0;
                self.gate_enabled = true;
                self.gate_thresh_db = -42.0;
                self.eq_low_db = 3.5;
                self.eq_low_mid_db = -2.0;
                self.eq_high_mid_db = 2.5;
                self.eq_high_db = 3.0;
                self.phone_enabled = false;
                self.comp_enabled = true;
                self.comp_thresh_db = -20.0;
                self.comp_ratio = 5.0;
                self.comp_makeup_db = 5.0;
                self.reverb_enabled = false;
                self.delay_enabled = false;
                self.duck_enabled = true;
                self.duck_atten_db = 10.0;
                self.delay_echo_hold = false;
            }
            ChannelPreset::EchoThrow => {
                self.phone_enabled = false;
                self.reverb_enabled = true;
                self.reverb_type_idx = ReverbType::Hall.as_u8();
                self.reverb_decay = 0.78;
                self.reverb_mix = 0.36;
                self.delay_enabled = true;
                self.delay_sync_idx = DelaySyncDiv::DottedEighth.as_u8();
                self.delay_feedback = 0.62;
                self.delay_ping_pong = true;
                self.delay_mix = 0.48;
                self.delay_echo_hold = false;
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MiniMixScene {
    pub name: String,
    pub channels: Vec<MiniMixChannelConfig>,
}

fn default_channels() -> Vec<MiniMixChannelConfig> {
    (0..MINIMIX_STRIPS).map(MiniMixChannelConfig::new_default).collect()
}

fn default_scenes() -> Vec<MiniMixScene> {
    let mut show = default_channels();
    show[0].apply_preset(ChannelPreset::VozShow);
    show[0].duck_enabled = true;

    let mut loc = default_channels();
    loc[0].apply_preset(ChannelPreset::Locutor);

    let mut acustico = default_channels();
    acustico[0].apply_preset(ChannelPreset::VozShow);
    acustico[0].route_mode = ChannelRouteMode::WetOnly;
    acustico[0].reverb_mix = 0.42;
    acustico[4].enabled = true;
    acustico[4].name = "VIOLÃO 5/6".to_string();
    acustico[4].reverb_enabled = true;
    acustico[4].reverb_mix = 0.25;

    vec![
        MiniMixScene {
            name: "Show Balada".to_string(),
            channels: show,
        },
        MiniMixScene {
            name: "Locução / Rádio".to_string(),
            channels: loc,
        },
        MiniMixScene {
            name: "Voz e Violão (Wet)".to_string(),
            channels: acustico,
        },
    ]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MiniMixConfig {
    #[serde(default = "default_true")]
    pub flow8_grouped_layout: bool,
    #[serde(default)]
    pub primary_mic_channel: usize,
    #[serde(default = "default_channels")]
    pub channels: Vec<MiniMixChannelConfig>,
    #[serde(default = "default_scenes")]
    pub scenes: Vec<MiniMixScene>,
}

impl Default for MiniMixConfig {
    fn default() -> Self {
        Self {
            flow8_grouped_layout: true,
            primary_mic_channel: 0,
            channels: default_channels(),
            scenes: default_scenes(),
        }
    }
}

impl MiniMixConfig {
    pub fn ensure_valid(&mut self) {
        if self.channels.len() < MINIMIX_STRIPS {
            for i in self.channels.len()..MINIMIX_STRIPS {
                self.channels.push(MiniMixChannelConfig::new_default(i));
            }
        } else if self.channels.len() > MINIMIX_STRIPS {
            self.channels.truncate(MINIMIX_STRIPS);
        }
        if self.primary_mic_channel >= MINIMIX_STRIPS {
            self.primary_mic_channel = 0;
        }
    }
}

pub enum MiniMixCommand {
    UpdateChannel {
        idx: usize,
        cfg: Box<MiniMixChannelConfig>,
    },
    SyncAll(Vec<MiniMixChannelConfig>),
    SetAfbNotches {
        idx: usize,
        notches: Vec<FeedbackNotch>,
    },
    ClearAfbNotches(usize),
    PanicFx,
}

pub struct MiniMixShared {
    pub peak_l_bits: [AtomicU32; MINIMIX_STRIPS],
    pub peak_r_bits: [AtomicU32; MINIMIX_STRIPS],
    pub gr_db_bits: [AtomicU32; MINIMIX_STRIPS],
    pub in_9_10_peak_bits: AtomicU32,
    pub duck_gain_bits: AtomicU32,
    pub input_channels_seen: AtomicU8,
    pub panic_active: AtomicBool,
    pub afb_rev: AtomicU64,
    pub afb_notches: Mutex<[[Option<FeedbackNotch>; MAX_AFB_NOTCHES]; MINIMIX_STRIPS]>,
}

impl Default for MiniMixShared {
    fn default() -> Self {
        Self::new()
    }
}

impl MiniMixShared {
    pub fn new() -> Self {
        Self {
            peak_l_bits: std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits())),
            peak_r_bits: std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits())),
            gr_db_bits: std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits())),
            in_9_10_peak_bits: AtomicU32::new(0.0_f32.to_bits()),
            duck_gain_bits: AtomicU32::new(1.0_f32.to_bits()),
            input_channels_seen: AtomicU8::new(0),
            panic_active: AtomicBool::new(false),
            afb_rev: AtomicU64::new(0),
            afb_notches: Mutex::new([[None; MAX_AFB_NOTCHES]; MINIMIX_STRIPS]),
        }
    }

    #[inline]
    pub fn afb_revision(&self) -> u64 {
        self.afb_rev.load(Ordering::Acquire)
    }

    pub fn try_publish_afb_notches(
        &self,
        ch: usize,
        snapshot: [Option<FeedbackNotch>; MAX_AFB_NOTCHES],
    ) -> bool {
        if ch >= MINIMIX_STRIPS {
            return false;
        }
        if let Ok(mut guard) = self.afb_notches.try_lock() {
            guard[ch] = snapshot;
            self.afb_rev.fetch_add(1, Ordering::Release);
            true
        } else {
            false
        }
    }

    pub fn read_afb_notches(&self) -> [[Option<FeedbackNotch>; MAX_AFB_NOTCHES]; MINIMIX_STRIPS] {
        self.afb_notches
            .lock()
            .map(|g| *g)
            .unwrap_or([[None; MAX_AFB_NOTCHES]; MINIMIX_STRIPS])
    }

    #[inline]
    pub fn channel_peaks(&self, idx: usize) -> (f32, f32) {
        if idx >= MINIMIX_STRIPS {
            return (0.0, 0.0);
        }
        (
            f32::from_bits(self.peak_l_bits[idx].load(Ordering::Relaxed)),
            f32::from_bits(self.peak_r_bits[idx].load(Ordering::Relaxed)),
        )
    }

    #[inline]
    pub fn channel_gr_db(&self, idx: usize) -> f32 {
        if idx >= MINIMIX_STRIPS {
            return 0.0;
        }
        f32::from_bits(self.gr_db_bits[idx].load(Ordering::Relaxed))
    }

    #[inline]
    pub fn duck_gain(&self) -> f32 {
        f32::from_bits(self.duck_gain_bits.load(Ordering::Relaxed)).clamp(0.08, 1.0)
    }

    #[inline]
    pub fn in_9_10_peak(&self) -> f32 {
        f32::from_bits(self.in_9_10_peak_bits.load(Ordering::Relaxed))
    }
}

struct StripDsp {
    cfg: MiniMixChannelConfig,
    gate: NoiseGate,
    afb: FeedbackSuppressor,
    eq: ChannelEq4Band,
    phone: TelephoneFx,
    comp: VocalCompressor,
    reverb: StereoReverb,
    delay: StereoDelay,
    peak_l: f32,
    peak_r: f32,
}

impl StripDsp {
    fn new(cfg: MiniMixChannelConfig, sample_rate: u32, ch_idx: usize) -> Self {
        let mut afb = FeedbackSuppressor::new_with_offset(sample_rate, ch_idx * 512);
        afb.sync_notches(&cfg.afb_notches);
        Self {
            cfg,
            gate: NoiseGate::new(sample_rate),
            afb,
            eq: ChannelEq4Band::new(sample_rate),
            phone: TelephoneFx::new(sample_rate),
            comp: VocalCompressor::new(sample_rate),
            reverb: StereoReverb::new(sample_rate),
            delay: StereoDelay::new(sample_rate),
            peak_l: 0.0,
            peak_r: 0.0,
        }
    }

    fn set_sample_rate(&mut self, sr: u32) {
        self.gate.set_sample_rate(sr);
        self.afb.set_sample_rate(sr);
        self.eq.set_sample_rate(sr);
        self.phone.set_sample_rate(sr);
        self.comp.set_sample_rate(sr);
        self.reverb.set_sample_rate(sr);
        self.delay.set_sample_rate(sr);
    }

    fn panic_clear(&mut self) {
        self.gate.reset();
        self.afb.reset();
        self.eq.reset_state();
        self.phone.reset_state();
        self.comp.reset();
        self.reverb.clear();
        self.delay.clear();
        self.cfg.delay_echo_hold = false;
        self.cfg.reverb_enabled = false;
        self.cfg.delay_enabled = false;
        self.cfg.afb_learn_enabled = false;
    }
}

pub struct MiniMixSlot {
    shared: Arc<MiniMixShared>,
    cmd_rx: Receiver<MiniMixCommand>,
    strips: [StripDsp; MINIMIX_STRIPS],
    in_9_10_peak: f32,
    last_valid_ch: u8,
}

impl MiniMixSlot {
    pub fn new(
        shared: Arc<MiniMixShared>,
        cmd_rx: Receiver<MiniMixCommand>,
        cfg: &MiniMixConfig,
        sample_rate: u32,
    ) -> Self {
        let strips = std::array::from_fn(|i| {
            let c = cfg
                .channels
                .get(i)
                .cloned()
                .unwrap_or_else(|| MiniMixChannelConfig::new_default(i));
            StripDsp::new(c, sample_rate, i)
        });
        for (i, s) in strips.iter().enumerate() {
            let _ = shared.try_publish_afb_notches(i, s.afb.notches_snapshot());
        }
        Self {
            shared,
            cmd_rx,
            strips,
            in_9_10_peak: 0.0,
            last_valid_ch: 0,
        }
    }

    pub fn prepare_block(&mut self, sr: u32) {
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            match cmd {
                MiniMixCommand::UpdateChannel { idx, cfg } => {
                    if idx < MINIMIX_STRIPS {
                        let s = &mut self.strips[idx];
                        // Clear reverb/delay tails when engaging FX bypass so un-bypassing stays clean
                        if !s.cfg.fx_bypass && cfg.fx_bypass {
                            s.reverb.clear();
                            s.delay.clear();
                        }
                        // Preserve live audio-thread AFB notches; UI mutates them via explicit commands
                        let live_notches = std::mem::take(&mut s.cfg.afb_notches);
                        s.cfg = *cfg;
                        s.cfg.afb_notches = live_notches;
                        self.shared.panic_active.store(false, Ordering::Relaxed);
                    }
                }
                MiniMixCommand::SetAfbNotches { idx, notches } => {
                    if idx < MINIMIX_STRIPS {
                        let s = &mut self.strips[idx];
                        s.afb.sync_notches(&notches);
                        s.cfg.afb_notches = s.afb.notches_snapshot().iter().flatten().copied().collect();
                        let _ = self
                            .shared
                            .try_publish_afb_notches(idx, s.afb.notches_snapshot());
                        s.afb.clear_dirty();
                    }
                }
                MiniMixCommand::ClearAfbNotches(idx) => {
                    if idx < MINIMIX_STRIPS {
                        let s = &mut self.strips[idx];
                        s.afb.sync_notches(&[]);
                        s.cfg.afb_notches.clear();
                        let _ = self
                            .shared
                            .try_publish_afb_notches(idx, s.afb.notches_snapshot());
                        s.afb.clear_dirty();
                    }
                }
                MiniMixCommand::SyncAll(list) => {
                    for (i, c) in list.into_iter().take(MINIMIX_STRIPS).enumerate() {
                        self.strips[i].afb.sync_notches(&c.afb_notches);
                        self.strips[i].cfg = c;
                        let _ = self.shared.try_publish_afb_notches(
                            i,
                            self.strips[i].afb.notches_snapshot(),
                        );
                        self.strips[i].afb.clear_dirty();
                    }
                    self.shared.panic_active.store(false, Ordering::Relaxed);
                }
                MiniMixCommand::PanicFx => {
                    for s in &mut self.strips {
                        s.panic_clear();
                    }
                    self.shared.panic_active.store(true, Ordering::Relaxed);
                }
            }
        }
        for s in &mut self.strips {
            s.set_sample_rate(sr);
        }
    }

    /// Processa 1 frame das entradas ao vivo da FLOW 8 (canais 1..8).
    /// **IMPORTANTE:** `samples[8]` e `samples[9]` (`USB IN 9/10`) são apenas medidos e
    /// **NUNCA** somados ao Master (trava anti-microfonia/loopback).
    ///
    /// Retorna `(out_l, out_r, pfl_l, pfl_r, duck_triggered, duck_atten_db, duck_release_ms)`.
    #[inline]
    pub fn process_frame(
        &mut self,
        in_frame: &LiveInputFrame,
        live_bpm: f32,
        peak_decay: f32,
        grouped_layout: bool,
    ) -> (f32, f32, f32, f32, bool, f32, f32) {
        self.last_valid_ch = in_frame.valid_channels;
        if in_frame.valid_channels >= 10 {
            let p910 = in_frame.samples[8].abs().max(in_frame.samples[9].abs());
            self.in_9_10_peak = (self.in_9_10_peak * peak_decay).max(p910.min(1.5));
        } else {
            self.in_9_10_peak *= peak_decay;
        }
        if self.in_9_10_peak < 1e-6 {
            self.in_9_10_peak = 0.0;
        }

        let any_solo = self.strips.iter().enumerate().any(|(i, s)| {
            if grouped_layout && (i == 5 || i == 7) {
                false
            } else {
                s.cfg.enabled && s.cfg.solo
            }
        });

        let mut master_l = 0.0f32;
        let mut master_r = 0.0f32;
        let mut pfl_l = 0.0f32;
        let mut pfl_r = 0.0f32;
        let mut duck_triggered = false;
        let mut duck_atten_db = 8.0f32;
        let mut duck_rel_ms = 450.0f32;

        for i in 0..MINIMIX_STRIPS {
            // No modo agrupado (fiel à FLOW 8), CH 6 e CH 8 são processados como o lado R dos pares 5/6 e 7/8
            if grouped_layout && (i == 5 || i == 7) {
                self.strips[i].peak_l = 0.0;
                self.strips[i].peak_r = 0.0;
                continue;
            }
            let is_stereo_pair = grouped_layout && (i == 4 || i == 6);
            let s = &mut self.strips[i];

            if !s.cfg.enabled {
                s.peak_l *= peak_decay;
                s.peak_r *= peak_decay;
                continue;
            }

            let raw_l = if i < in_frame.valid_channels as usize {
                in_frame.samples[i]
            } else {
                0.0
            };
            let raw_r = if is_stereo_pair && (i + 1) < in_frame.valid_channels as usize {
                in_frame.samples[i + 1]
            } else {
                raw_l
            };

            let trim = db_to_lin(s.cfg.trim_db) * if s.cfg.phase_invert { -1.0 } else { 1.0 };
            let mut xl = raw_l * trim;
            let mut xr = raw_r * trim;

            let (mut proc_l, mut proc_r) = (xl, xr);
            let (mut wet_l, mut wet_r) = (0.0f32, 0.0f32);

            if !s.cfg.fx_bypass {
                // 1. Noise Gate
                let (gl, gr) = s
                    .gate
                    .process_frame(proc_l, proc_r, s.cfg.gate_enabled, s.cfg.gate_thresh_db);
                proc_l = gl;
                proc_r = gr;

                // 1.5 Anti-Microfonia (EQ Corretivo Notch separado do EQ principal)
                let (al, ar) = s.afb.process_frame(
                    proc_l,
                    proc_r,
                    s.cfg.afb_eq_enabled,
                    s.cfg.afb_learn_enabled,
                    s.cfg.afb_sensitivity,
                );
                proc_l = al;
                proc_r = ar;
                if s.afb.is_dirty()
                    && self
                        .shared
                        .try_publish_afb_notches(i, s.afb.notches_snapshot())
                {
                    s.afb.clear_dirty();
                }

                // 2. EQ Paramétrico 4 Bandas + HPF
                s.eq.update(
                    s.cfg.hpf_enabled,
                    s.cfg.hpf_hz,
                    s.cfg.eq_low_db,
                    s.cfg.eq_low_mid_db,
                    s.cfg.eq_high_mid_db,
                    s.cfg.eq_high_db,
                );
                let (el, er) = s.eq.process_frame(proc_l, proc_r);
                proc_l = el;
                proc_r = er;

                // 3. Voz de Telefone / Rádio AM / Megafone
                let (tl, tr) = s.phone.process_frame(
                    proc_l,
                    proc_r,
                    s.cfg.phone_enabled,
                    s.cfg.phone_mode(),
                    s.cfg.phone_drive,
                    s.cfg.phone_mix,
                );
                proc_l = tl;
                proc_r = tr;

                // 4. Compressor Vocal
                let (cl, cr) = s.comp.process_frame(
                    proc_l,
                    proc_r,
                    s.cfg.comp_enabled,
                    s.cfg.comp_thresh_db,
                    s.cfg.comp_ratio,
                    s.cfg.comp_makeup_db,
                );
                proc_l = cl;
                proc_r = cr;

                // 5. Reverb Estéreo
                let (rl, rr) = s.reverb.process_wet(
                    proc_l,
                    proc_r,
                    s.cfg.reverb_enabled,
                    s.cfg.reverb_type(),
                    s.cfg.reverb_decay,
                    s.cfg.reverb_damping,
                    s.cfg.reverb_pre_delay_ms,
                    s.cfg.reverb_mix,
                );
                wet_l += rl;
                wet_r += rr;

                // 6. Delay Estéreo / Ping-Pong com Sync BPM & Echo Hold
                let (dl, dr) = s.delay.process_wet(
                    proc_l,
                    proc_r,
                    s.cfg.delay_enabled,
                    s.cfg.delay_sync(),
                    live_bpm,
                    s.cfg.delay_time_ms,
                    s.cfg.delay_feedback,
                    s.cfg.delay_ping_pong,
                    s.cfg.delay_echo_hold,
                    s.cfg.delay_mix,
                );
                wet_l += dl;
                wet_r += dr;
            } else {
                s.comp.last_gr_db = 0.0;
            }

            // Insert envia voz processada + FX; WetOnly envia APENAS a cauda de Reverb/Delay (evita voz dobrada)
            xl = match s.cfg.route_mode {
                ChannelRouteMode::Insert => proc_l + wet_l,
                ChannelRouteMode::WetOnly => wet_l,
            };
            xr = match s.cfg.route_mode {
                ChannelRouteMode::Insert => proc_r + wet_r,
                ChannelRouteMode::WetOnly => wet_r,
            };

            let fader = db_to_lin(s.cfg.fader_db);
            let pan = s.cfg.pan.clamp(-1.0, 1.0);
            let pan_l = ((1.0 - pan) * 0.5).sqrt();
            let pan_r = ((1.0 + pan) * 0.5).sqrt();

            // Medição pré-mute para ajudar a regular ganho na passagem de som
            // Em WetOnly, reflete o sinal seco da mesa caso reverb/delay estejam desligados
            let (meter_src_l, meter_src_r) = match s.cfg.route_mode {
                ChannelRouteMode::Insert => (xl, xr),
                ChannelRouteMode::WetOnly => (xl.abs().max(proc_l.abs()), xr.abs().max(proc_r.abs())),
            };
            let meter_l = (meter_src_l.abs() * fader).min(1.5);
            let meter_r = (meter_src_r.abs() * fader).min(1.5);
            s.peak_l = (s.peak_l * peak_decay).max(meter_l);
            s.peak_r = (s.peak_r * peak_decay).max(meter_r);
            if s.peak_l < 1e-6 {
                s.peak_l = 0.0;
            }
            if s.peak_r < 1e-6 {
                s.peak_r = 0.0;
            }

            // PFL pré-fader (mesmo se fader estiver em -inf)
            if s.cfg.pfl {
                pfl_l += proc_l + wet_l;
                pfl_r += proc_r + wet_r;
            }

            let audible = !s.cfg.mute && (!any_solo || s.cfg.solo);
            if audible {
                master_l += xl * fader * pan_l;
                master_r += xr * fader * pan_r;

                if s.cfg.duck_enabled {
                    let level = proc_l.abs().max(proc_r.abs());
                    if level >= db_to_lin(s.cfg.duck_thresh_db) {
                        duck_triggered = true;
                        duck_atten_db = duck_atten_db.max(s.cfg.duck_atten_db);
                        duck_rel_ms = s.cfg.duck_release_ms;
                    }
                }
            }
        }

        (
            master_l,
            master_r,
            pfl_l,
            pfl_r,
            duck_triggered,
            duck_atten_db,
            duck_rel_ms,
        )
    }

    pub fn flush_telemetry(&self, duck_gain: f32) {
        self.shared
            .input_channels_seen
            .store(self.last_valid_ch, Ordering::Relaxed);
        self.shared
            .in_9_10_peak_bits
            .store(self.in_9_10_peak.to_bits(), Ordering::Relaxed);
        self.shared
            .duck_gain_bits
            .store(duck_gain.to_bits(), Ordering::Relaxed);
        for (i, s) in self.strips.iter().enumerate() {
            self.shared.peak_l_bits[i].store(s.peak_l.to_bits(), Ordering::Relaxed);
            self.shared.peak_r_bits[i].store(s.peak_r.to_bits(), Ordering::Relaxed);
            self.shared.gr_db_bits[i].store(s.comp.last_gr_db.to_bits(), Ordering::Relaxed);
        }
    }
}

pub struct MiniMixHandle {
    pub shared: Arc<MiniMixShared>,
    pub grouped_layout: Arc<AtomicBool>,
    cmd_tx: Sender<MiniMixCommand>,
}

impl MiniMixHandle {
    pub fn spawn(cfg: &MiniMixConfig, sample_rate: u32) -> (Self, MiniMixSlot) {
        let shared = Arc::new(MiniMixShared::new());
        let grouped_layout = Arc::new(AtomicBool::new(cfg.flow8_grouped_layout));
        let (cmd_tx, cmd_rx) = unbounded();
        let slot = MiniMixSlot::new(Arc::clone(&shared), cmd_rx, cfg, sample_rate);
        (
            Self {
                shared,
                grouped_layout,
                cmd_tx,
            },
            slot,
        )
    }

    pub fn update_channel(&self, idx: usize, cfg: &MiniMixChannelConfig) {
        let _ = self.cmd_tx.send(MiniMixCommand::UpdateChannel {
            idx,
            cfg: Box::new(cfg.clone()),
        });
    }

    pub fn set_afb_notches(&self, idx: usize, notches: &[FeedbackNotch]) {
        let _ = self.cmd_tx.send(MiniMixCommand::SetAfbNotches {
            idx,
            notches: notches.to_vec(),
        });
    }

    pub fn clear_afb_notches(&self, idx: usize) {
        let _ = self.cmd_tx.send(MiniMixCommand::ClearAfbNotches(idx));
    }

    pub fn sync_all(&self, cfg: &MiniMixConfig) {
        self.grouped_layout
            .store(cfg.flow8_grouped_layout, Ordering::Relaxed);
        let _ = self
            .cmd_tx
            .send(MiniMixCommand::SyncAll(cfg.channels.clone()));
    }

    pub fn panic_fx(&self) {
        let _ = self.cmd_tx.send(MiniMixCommand::PanicFx);
    }
}

/// Parâmetros atômicos de FX para cada Deck (controlados na aba lateral `EFEITOS`).
pub struct DeckFxShared {
    pub filter_pos_bits: AtomicU32,
    pub phone_enabled: AtomicBool,
    pub phone_mode_idx: AtomicU8,
    pub phone_mix_bits: AtomicU32,
    pub flanger_enabled: AtomicBool,
    pub flanger_rate_bits: AtomicU32,
    pub flanger_mix_bits: AtomicU32,
    pub delay_enabled: AtomicBool,
    pub delay_sync_idx: AtomicU8,
    pub delay_time_ms_bits: AtomicU32,
    pub delay_feedback_bits: AtomicU32,
    pub delay_mix_bits: AtomicU32,
    pub delay_echo_hold: AtomicBool,
    pub reverb_enabled: AtomicBool,
    pub reverb_decay_bits: AtomicU32,
    pub reverb_mix_bits: AtomicU32,
    pub panic_clear_pending: AtomicBool,
}

impl Default for DeckFxShared {
    fn default() -> Self {
        Self::new()
    }
}

impl DeckFxShared {
    pub fn new() -> Self {
        Self {
            filter_pos_bits: AtomicU32::new(0.0_f32.to_bits()),
            phone_enabled: AtomicBool::new(false),
            phone_mode_idx: AtomicU8::new(0),
            phone_mix_bits: AtomicU32::new(1.0_f32.to_bits()),
            flanger_enabled: AtomicBool::new(false),
            flanger_rate_bits: AtomicU32::new(0.45_f32.to_bits()),
            flanger_mix_bits: AtomicU32::new(0.45_f32.to_bits()),
            delay_enabled: AtomicBool::new(false),
            delay_sync_idx: AtomicU8::new(DelaySyncDiv::Quarter.as_u8()),
            delay_time_ms_bits: AtomicU32::new(375.0_f32.to_bits()),
            delay_feedback_bits: AtomicU32::new(0.42_f32.to_bits()),
            delay_mix_bits: AtomicU32::new(0.32_f32.to_bits()),
            delay_echo_hold: AtomicBool::new(false),
            reverb_enabled: AtomicBool::new(false),
            reverb_decay_bits: AtomicU32::new(0.62_f32.to_bits()),
            reverb_mix_bits: AtomicU32::new(0.28_f32.to_bits()),
            panic_clear_pending: AtomicBool::new(false),
        }
    }

    pub fn reset_all(&self) {
        self.filter_pos_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
        self.phone_enabled.store(false, Ordering::Relaxed);
        self.flanger_enabled.store(false, Ordering::Relaxed);
        self.delay_enabled.store(false, Ordering::Relaxed);
        self.delay_echo_hold.store(false, Ordering::Relaxed);
        self.reverb_enabled.store(false, Ordering::Relaxed);
        self.panic_clear_pending.store(true, Ordering::Release);
    }

    pub fn any_active(&self) -> bool {
        let f = f32::from_bits(self.filter_pos_bits.load(Ordering::Relaxed)).abs() >= 0.02;
        f || self.phone_enabled.load(Ordering::Relaxed)
            || self.flanger_enabled.load(Ordering::Relaxed)
            || self.delay_enabled.load(Ordering::Relaxed)
            || self.delay_echo_hold.load(Ordering::Relaxed)
            || self.reverb_enabled.load(Ordering::Relaxed)
    }
}

/// Processador de FX de um Deck dentro do callback de áudio (~0% CPU quando tudo desligado).
pub struct DeckFxProcessor {
    filter: DjFilterFx,
    phone: TelephoneFx,
    flanger: FlangerFx,
    delay: StereoDelay,
    reverb: StereoReverb,
}

impl DeckFxProcessor {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            filter: DjFilterFx::new(sample_rate),
            phone: TelephoneFx::new(sample_rate),
            flanger: FlangerFx::new(sample_rate),
            delay: StereoDelay::new(sample_rate),
            reverb: StereoReverb::new(sample_rate),
        }
    }

    pub fn set_sample_rate(&mut self, sr: u32) {
        self.filter.set_sample_rate(sr);
        self.phone.set_sample_rate(sr);
        self.flanger.set_sample_rate(sr);
        self.delay.set_sample_rate(sr);
        self.reverb.set_sample_rate(sr);
    }

    #[inline]
    pub fn process_frame(
        &mut self,
        shared: &DeckFxShared,
        left: f32,
        right: f32,
        live_bpm: f32,
    ) -> (f32, f32) {
        if shared.panic_clear_pending.swap(false, Ordering::AcqRel) {
            self.filter.reset();
            self.phone.reset_state();
            self.flanger.clear();
            self.delay.clear();
            self.reverb.clear();
        }
        let filter_pos = f32::from_bits(shared.filter_pos_bits.load(Ordering::Relaxed));
        let phone_en = shared.phone_enabled.load(Ordering::Relaxed);
        let flanger_en = shared.flanger_enabled.load(Ordering::Relaxed);
        let delay_en = shared.delay_enabled.load(Ordering::Relaxed);
        let echo_hold = shared.delay_echo_hold.load(Ordering::Relaxed);
        let rev_en = shared.reverb_enabled.load(Ordering::Relaxed);

        if filter_pos.abs() < 0.02
            && !phone_en
            && !flanger_en
            && !delay_en
            && !echo_hold
            && !rev_en
        {
            return (left, right);
        }

        let (mut l, mut r) = self.filter.process_frame(left, right, filter_pos);
        if phone_en {
            let mode = TelephoneMode::from_u8(shared.phone_mode_idx.load(Ordering::Relaxed));
            let mix = f32::from_bits(shared.phone_mix_bits.load(Ordering::Relaxed));
            let (pl, pr) = self.phone.process_frame(l, r, true, mode, 0.35, mix);
            l = pl;
            r = pr;
        }
        if flanger_en {
            let rate = f32::from_bits(shared.flanger_rate_bits.load(Ordering::Relaxed));
            let mix = f32::from_bits(shared.flanger_mix_bits.load(Ordering::Relaxed));
            let (fl, fr) = self.flanger.process_frame(l, r, true, rate, mix);
            l = fl;
            r = fr;
        }
        let (mut wl, mut wr) = (0.0f32, 0.0f32);
        if rev_en {
            let dec = f32::from_bits(shared.reverb_decay_bits.load(Ordering::Relaxed));
            let mix = f32::from_bits(shared.reverb_mix_bits.load(Ordering::Relaxed));
            let (rl, rr) =
                self.reverb
                    .process_wet(l, r, true, ReverbType::Hall, dec, 0.42, 16.0, mix);
            wl += rl;
            wr += rr;
        }
        if delay_en || echo_hold {
            let sync = DelaySyncDiv::from_u8(shared.delay_sync_idx.load(Ordering::Relaxed));
            let t_ms = f32::from_bits(shared.delay_time_ms_bits.load(Ordering::Relaxed));
            let fb = f32::from_bits(shared.delay_feedback_bits.load(Ordering::Relaxed));
            let mix = f32::from_bits(shared.delay_mix_bits.load(Ordering::Relaxed));
            let (dl, dr) = self.delay.process_wet(
                l, r, delay_en, sync, live_bpm, t_ms, fb, true, echo_hold, mix,
            );
            wl += dl;
            wr += dr;
        }
        (l + wl, r + wr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_minimix_insert_vs_wet_only_routing() {
        let mut cfg = MiniMixConfig::default();
        cfg.channels[0].enabled = true;
        cfg.channels[0].route_mode = ChannelRouteMode::Insert;
        cfg.channels[0].comp_enabled = false;
        cfg.channels[0].hpf_enabled = false;
        cfg.channels[0].reverb_enabled = false;
        cfg.channels[0].delay_enabled = false;

        let (handle, mut slot) = MiniMixHandle::spawn(&cfg, 48_000);
        let mut frame = LiveInputFrame {
            samples: [0.0; MAX_LIVE_IN_CHANNELS],
            valid_channels: 10,
        };
        frame.samples[0] = 0.5;

        let (il, ir, _, _, _, _, _) = slot.process_frame(&frame, 120.0, 0.999, true);
        assert!(il.abs() > 0.25 && ir.abs() > 0.25, "Insert must pass dry signal");

        // Alterna para WetOnly sem reverb/delay -> saída seca deve ser ZERO
        let mut wet_ch = cfg.channels[0].clone();
        wet_ch.route_mode = ChannelRouteMode::WetOnly;
        handle.update_channel(0, &wet_ch);
        slot.prepare_block(48_000);

        let (wl, wr, _, _, _, _, _) = slot.process_frame(&frame, 120.0, 0.999, true);
        assert!(
            wl.abs() < 1e-6 && wr.abs() < 1e-6,
            "WetOnly without FX must not leak dry voice ({wl}, {wr})"
        );
    }

    #[test]
    fn test_minimix_blocks_in_9_10_anti_loopback() {
        let cfg = MiniMixConfig::default();
        let (_handle, mut slot) = MiniMixHandle::spawn(&cfg, 48_000);
        let mut frame = LiveInputFrame {
            samples: [0.0; MAX_LIVE_IN_CHANNELS],
            valid_channels: 10,
        };
        // Apenas USB IN 9/10 com sinal forte (Main Mix da mesa)
        frame.samples[8] = 0.95;
        frame.samples[9] = 0.95;

        let (ml, mr, pfl_l, pfl_r, _, _, _) = slot.process_frame(&frame, 120.0, 0.999, true);
        slot.flush_telemetry(1.0);
        assert!(ml.abs() < 1e-6 && mr.abs() < 1e-6, "IN 9/10 MUST never reach master");
        assert!(pfl_l.abs() < 1e-6 && pfl_r.abs() < 1e-6);
        assert!(slot.shared.in_9_10_peak() > 0.9, "meter should still detect IN 9/10");
    }

    #[test]
    fn test_minimix_panic_fx_silences_reverb_delay_tails() {
        let mut cfg = MiniMixConfig::default();
        cfg.channels[0].apply_preset(ChannelPreset::EchoThrow);
        cfg.channels[0].route_mode = ChannelRouteMode::WetOnly;
        let (handle, mut slot) = MiniMixHandle::spawn(&cfg, 48_000);
        let mut frame = LiveInputFrame {
            samples: [0.0; MAX_LIVE_IN_CHANNELS],
            valid_channels: 10,
        };
        let mut tail = 0.0f32;
        for i in 0..8_000 {
            frame.samples[0] = if i < 200 { 0.8 } else { 0.0 };
            let (l, _, _, _, _, _, _) = slot.process_frame(&frame, 120.0, 0.999, true);
            tail = tail.max(l.abs());
        }
        assert!(tail > 0.02, "expected audible FX tail before panic");

        handle.panic_fx();
        slot.prepare_block(48_000);
        frame.samples[0] = 0.0;
        let (after, _, _, _, _, _, _) = slot.process_frame(&frame, 120.0, 0.999, true);
        assert!(after.abs() < 1e-6, "expected silent output immediately after panic_fx");
    }

    #[test]
    fn test_minimix_presets_configure_telephone_and_voz_show() {
        let mut ch = MiniMixChannelConfig::new_default(0);
        ch.apply_preset(ChannelPreset::VozTelefone);
        assert!(ch.phone_enabled);
        assert_eq!(ch.phone_mode(), TelephoneMode::Telefone);

        ch.apply_preset(ChannelPreset::VozShow);
        assert!(!ch.phone_enabled);
        assert!(ch.reverb_enabled);
        assert!(ch.delay_enabled);
        assert!(ch.comp_enabled);
    }
}
