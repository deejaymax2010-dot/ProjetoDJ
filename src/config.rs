use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelRouting {
    StereoMaster {
        left: usize,
        right: usize,
    },
    MultiChannel {
        master_pair: (usize, usize),
        cue_pair: (usize, usize),
    },
    SplitMono {
        master_ch: usize,
        cue_ch: usize,
    },
}

impl Default for ChannelRouting {
    fn default() -> Self {
        Self::StereoMaster { left: 0, right: 1 }
    }
}

impl ChannelRouting {
    pub fn label_pt(&self) -> String {
        match self {
            Self::StereoMaster { left, right } => {
                format!("Estéreo Master (Canais {}/{})", left + 1, right + 1)
            }
            Self::MultiChannel {
                master_pair,
                cue_pair,
            } => format!(
                "Multicanal ASIO (Master {}/{} • Fone {}/{})",
                master_pair.0 + 1,
                master_pair.1 + 1,
                cue_pair.0 + 1,
                cue_pair.1 + 1
            ),
            Self::SplitMono { master_ch, cue_ch } => format!(
                "Split Mono (Master Canal {} • Fone Canal {})",
                master_ch + 1,
                cue_ch + 1
            ),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AudioConfig {
    pub preferred_host: Option<String>,
    pub device_id: Option<String>,
    pub sample_rate: u32,
    pub buffer_size: u32,
    pub routing: ChannelRouting,
    #[serde(default)]
    pub enable_live_input: bool,
    #[serde(default)]
    pub input_device_id: Option<String>,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            preferred_host: if cfg!(target_os = "windows") {
                Some("WASAPI".to_string())
            } else {
                None
            },
            device_id: None,
            sample_rate: 48_000,
            buffer_size: 256,
            routing: ChannelRouting::default(),
            enable_live_input: false,
            input_device_id: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutomixConfig {
    pub crossfade_secs: f32,
    pub trigger_remaining_secs: f32,
    pub sync_bpm: bool,
    pub skip_played: bool,
    pub loop_playlist: bool,
}

impl Default for AutomixConfig {
    fn default() -> Self {
        Self {
            crossfade_secs: 6.0,
            trigger_remaining_secs: 7.0,
            sync_bpm: true,
            skip_played: true,
            loop_playlist: false,
        }
    }
}

fn default_ui_font_scale() -> f32 {
    1.0
}

fn default_pitch_range_pct() -> f32 {
    16.0
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutBinding {
    pub key: String,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub alt: bool,
}

impl ShortcutBinding {
    pub fn key(k: &str) -> Self {
        Self {
            key: k.to_string(),
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    pub fn ctrl(k: &str) -> Self {
        Self {
            key: k.to_string(),
            ctrl: true,
            shift: false,
            alt: false,
        }
    }

    pub fn empty() -> Self {
        Self {
            key: String::new(),
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.key.trim().is_empty()
    }

    pub fn display_label(&self) -> String {
        if self.is_empty() {
            return "Sem atalho".to_string();
        }
        let mut parts: Vec<&str> = Vec::with_capacity(4);
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.alt {
            parts.push("Alt");
        }
        let nice_key = match self.key.as_str() {
            "ArrowLeft" => "←",
            "ArrowRight" => "→",
            "ArrowUp" => "↑",
            "ArrowDown" => "↓",
            "Space" => "Espaço",
            "Minus" => "-",
            "Equals" => "=",
            "Comma" => ",",
            "Period" => ".",
            "Slash" => "/",
            other => other,
        };
        parts.push(nice_key);
        parts.join(" + ")
    }
}

fn def_a_play() -> ShortcutBinding {
    ShortcutBinding::key("Q")
}
fn def_a_cue() -> ShortcutBinding {
    ShortcutBinding::key("W")
}
fn def_a_stop() -> ShortcutBinding {
    ShortcutBinding::key("E")
}
fn def_a_set_cue() -> ShortcutBinding {
    ShortcutBinding::key("R")
}
fn def_a_sync() -> ShortcutBinding {
    ShortcutBinding::key("T")
}
fn def_a_pfl() -> ShortcutBinding {
    ShortcutBinding::key("A")
}
fn def_a_key_lock() -> ShortcutBinding {
    ShortcutBinding::key("S")
}
fn def_a_pitch_down() -> ShortcutBinding {
    ShortcutBinding::key("1")
}
fn def_a_pitch_up() -> ShortcutBinding {
    ShortcutBinding::key("2")
}
fn def_a_pitch_reset() -> ShortcutBinding {
    ShortcutBinding::key("3")
}

fn def_b_play() -> ShortcutBinding {
    ShortcutBinding::key("P")
}
fn def_b_cue() -> ShortcutBinding {
    ShortcutBinding::key("O")
}
fn def_b_stop() -> ShortcutBinding {
    ShortcutBinding::key("I")
}
fn def_b_set_cue() -> ShortcutBinding {
    ShortcutBinding::key("U")
}
fn def_b_sync() -> ShortcutBinding {
    ShortcutBinding::key("Y")
}
fn def_b_pfl() -> ShortcutBinding {
    ShortcutBinding::key("L")
}
fn def_b_key_lock() -> ShortcutBinding {
    ShortcutBinding::key("K")
}
fn def_b_pitch_down() -> ShortcutBinding {
    ShortcutBinding::key("8")
}
fn def_b_pitch_up() -> ShortcutBinding {
    ShortcutBinding::key("9")
}
fn def_b_pitch_reset() -> ShortcutBinding {
    ShortcutBinding::key("0")
}

fn def_xf_a() -> ShortcutBinding {
    ShortcutBinding::key("ArrowLeft")
}
fn def_xf_center() -> ShortcutBinding {
    ShortcutBinding::key("ArrowDown")
}
fn def_xf_b() -> ShortcutBinding {
    ShortcutBinding::key("ArrowRight")
}
fn def_focus_search() -> ShortcutBinding {
    ShortcutBinding::ctrl("F")
}
fn def_toggle_fullscreen() -> ShortcutBinding {
    ShortcutBinding::key("F11")
}
fn def_open_settings() -> ShortcutBinding {
    ShortcutBinding::key("F10")
}
fn def_pad(n: u8) -> ShortcutBinding {
    ShortcutBinding::key(&format!("F{n}"))
}
fn def_pad1() -> ShortcutBinding {
    def_pad(1)
}
fn def_pad2() -> ShortcutBinding {
    def_pad(2)
}
fn def_pad3() -> ShortcutBinding {
    def_pad(3)
}
fn def_pad4() -> ShortcutBinding {
    def_pad(4)
}
fn def_pad5() -> ShortcutBinding {
    def_pad(5)
}
fn def_pad6() -> ShortcutBinding {
    def_pad(6)
}
fn def_pad7() -> ShortcutBinding {
    def_pad(7)
}
fn def_pad8() -> ShortcutBinding {
    def_pad(8)
}
fn def_sample_stop_all() -> ShortcutBinding {
    ShortcutBinding::key("F9")
}
fn def_toggle_mic_tel() -> ShortcutBinding {
    ShortcutBinding {
        key: "T".to_string(),
        ctrl: false,
        shift: true,
        alt: false,
    }
}
fn def_toggle_mic_duck() -> ShortcutBinding {
    ShortcutBinding {
        key: "D".to_string(),
        ctrl: false,
        shift: true,
        alt: false,
    }
}
fn def_panic_fx() -> ShortcutBinding {
    ShortcutBinding::key("F12")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutsConfig {
    #[serde(default = "def_a_play")]
    pub deck_a_play: ShortcutBinding,
    #[serde(default = "def_a_cue")]
    pub deck_a_cue: ShortcutBinding,
    #[serde(default = "def_a_stop")]
    pub deck_a_stop: ShortcutBinding,
    #[serde(default = "def_a_set_cue")]
    pub deck_a_set_cue: ShortcutBinding,
    #[serde(default = "def_a_sync")]
    pub deck_a_sync: ShortcutBinding,
    #[serde(default = "def_a_pfl")]
    pub deck_a_pfl: ShortcutBinding,
    #[serde(default = "def_a_key_lock")]
    pub deck_a_key_lock: ShortcutBinding,
    #[serde(default = "def_a_pitch_down")]
    pub deck_a_pitch_down: ShortcutBinding,
    #[serde(default = "def_a_pitch_up")]
    pub deck_a_pitch_up: ShortcutBinding,
    #[serde(default = "def_a_pitch_reset")]
    pub deck_a_pitch_reset: ShortcutBinding,

    #[serde(default = "def_b_play")]
    pub deck_b_play: ShortcutBinding,
    #[serde(default = "def_b_cue")]
    pub deck_b_cue: ShortcutBinding,
    #[serde(default = "def_b_stop")]
    pub deck_b_stop: ShortcutBinding,
    #[serde(default = "def_b_set_cue")]
    pub deck_b_set_cue: ShortcutBinding,
    #[serde(default = "def_b_sync")]
    pub deck_b_sync: ShortcutBinding,
    #[serde(default = "def_b_pfl")]
    pub deck_b_pfl: ShortcutBinding,
    #[serde(default = "def_b_key_lock")]
    pub deck_b_key_lock: ShortcutBinding,
    #[serde(default = "def_b_pitch_down")]
    pub deck_b_pitch_down: ShortcutBinding,
    #[serde(default = "def_b_pitch_up")]
    pub deck_b_pitch_up: ShortcutBinding,
    #[serde(default = "def_b_pitch_reset")]
    pub deck_b_pitch_reset: ShortcutBinding,

    #[serde(default = "def_xf_a")]
    pub crossfader_a: ShortcutBinding,
    #[serde(default = "def_xf_center")]
    pub crossfader_center: ShortcutBinding,
    #[serde(default = "def_xf_b")]
    pub crossfader_b: ShortcutBinding,
    #[serde(default = "def_focus_search")]
    pub focus_search: ShortcutBinding,
    #[serde(default = "def_toggle_fullscreen")]
    pub toggle_fullscreen: ShortcutBinding,
    #[serde(default = "def_open_settings")]
    pub open_settings: ShortcutBinding,

    #[serde(default = "def_pad1")]
    pub sample_pad_1: ShortcutBinding,
    #[serde(default = "def_pad2")]
    pub sample_pad_2: ShortcutBinding,
    #[serde(default = "def_pad3")]
    pub sample_pad_3: ShortcutBinding,
    #[serde(default = "def_pad4")]
    pub sample_pad_4: ShortcutBinding,
    #[serde(default = "def_pad5")]
    pub sample_pad_5: ShortcutBinding,
    #[serde(default = "def_pad6")]
    pub sample_pad_6: ShortcutBinding,
    #[serde(default = "def_pad7")]
    pub sample_pad_7: ShortcutBinding,
    #[serde(default = "def_pad8")]
    pub sample_pad_8: ShortcutBinding,
    #[serde(default = "def_sample_stop_all")]
    pub sample_stop_all: ShortcutBinding,
    #[serde(default = "def_toggle_mic_tel")]
    pub toggle_mic_tel: ShortcutBinding,
    #[serde(default = "def_toggle_mic_duck")]
    pub toggle_mic_duck: ShortcutBinding,
    #[serde(default = "def_panic_fx")]
    pub panic_fx: ShortcutBinding,
}

impl Default for ShortcutsConfig {
    fn default() -> Self {
        Self {
            deck_a_play: def_a_play(),
            deck_a_cue: def_a_cue(),
            deck_a_stop: def_a_stop(),
            deck_a_set_cue: def_a_set_cue(),
            deck_a_sync: def_a_sync(),
            deck_a_pfl: def_a_pfl(),
            deck_a_key_lock: def_a_key_lock(),
            deck_a_pitch_down: def_a_pitch_down(),
            deck_a_pitch_up: def_a_pitch_up(),
            deck_a_pitch_reset: def_a_pitch_reset(),
            deck_b_play: def_b_play(),
            deck_b_cue: def_b_cue(),
            deck_b_stop: def_b_stop(),
            deck_b_set_cue: def_b_set_cue(),
            deck_b_sync: def_b_sync(),
            deck_b_pfl: def_b_pfl(),
            deck_b_key_lock: def_b_key_lock(),
            deck_b_pitch_down: def_b_pitch_down(),
            deck_b_pitch_up: def_b_pitch_up(),
            deck_b_pitch_reset: def_b_pitch_reset(),
            crossfader_a: def_xf_a(),
            crossfader_center: def_xf_center(),
            crossfader_b: def_xf_b(),
            focus_search: def_focus_search(),
            toggle_fullscreen: def_toggle_fullscreen(),
            open_settings: def_open_settings(),
            sample_pad_1: def_pad1(),
            sample_pad_2: def_pad2(),
            sample_pad_3: def_pad3(),
            sample_pad_4: def_pad4(),
            sample_pad_5: def_pad5(),
            sample_pad_6: def_pad6(),
            sample_pad_7: def_pad7(),
            sample_pad_8: def_pad8(),
            sample_stop_all: def_sample_stop_all(),
            toggle_mic_tel: def_toggle_mic_tel(),
            toggle_mic_duck: def_toggle_mic_duck(),
            panic_fx: def_panic_fx(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutGroup {
    DeckA,
    DeckB,
    MixerAndGeneral,
    SamplerAndMix,
}

impl ShortcutGroup {
    pub fn title(self) -> &'static str {
        match self {
            Self::DeckA => "DECK A",
            Self::DeckB => "DECK B",
            Self::MixerAndGeneral => "MIXER & GERAL",
            Self::SamplerAndMix => "SAMPLER & MINI MIX",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutAction {
    DeckAPlay,
    DeckACue,
    DeckAStop,
    DeckASetCue,
    DeckASync,
    DeckAPfl,
    DeckAKeyLock,
    DeckAPitchDown,
    DeckAPitchUp,
    DeckAPitchReset,
    DeckBPlay,
    DeckBCue,
    DeckBStop,
    DeckBSetCue,
    DeckBSync,
    DeckBPfl,
    DeckBKeyLock,
    DeckBPitchDown,
    DeckBPitchUp,
    DeckBPitchReset,
    CrossfaderA,
    CrossfaderCenter,
    CrossfaderB,
    FocusSearch,
    ToggleFullscreen,
    OpenSettings,
    SamplePad1,
    SamplePad2,
    SamplePad3,
    SamplePad4,
    SamplePad5,
    SamplePad6,
    SamplePad7,
    SamplePad8,
    SampleStopAll,
    ToggleMicTel,
    ToggleMicDuck,
    PanicFx,
}

impl ShortcutAction {
    pub const ALL: &'static [Self] = &[
        Self::DeckAPlay,
        Self::DeckACue,
        Self::DeckAStop,
        Self::DeckASetCue,
        Self::DeckASync,
        Self::DeckAPfl,
        Self::DeckAKeyLock,
        Self::DeckAPitchDown,
        Self::DeckAPitchUp,
        Self::DeckAPitchReset,
        Self::DeckBPlay,
        Self::DeckBCue,
        Self::DeckBStop,
        Self::DeckBSetCue,
        Self::DeckBSync,
        Self::DeckBPfl,
        Self::DeckBKeyLock,
        Self::DeckBPitchDown,
        Self::DeckBPitchUp,
        Self::DeckBPitchReset,
        Self::CrossfaderA,
        Self::CrossfaderCenter,
        Self::CrossfaderB,
        Self::FocusSearch,
        Self::ToggleFullscreen,
        Self::OpenSettings,
        Self::SamplePad1,
        Self::SamplePad2,
        Self::SamplePad3,
        Self::SamplePad4,
        Self::SamplePad5,
        Self::SamplePad6,
        Self::SamplePad7,
        Self::SamplePad8,
        Self::SampleStopAll,
        Self::ToggleMicTel,
        Self::ToggleMicDuck,
        Self::PanicFx,
    ];

    pub const SAMPLE_PADS: [Self; 8] = [
        Self::SamplePad1,
        Self::SamplePad2,
        Self::SamplePad3,
        Self::SamplePad4,
        Self::SamplePad5,
        Self::SamplePad6,
        Self::SamplePad7,
        Self::SamplePad8,
    ];

    pub fn group(self) -> ShortcutGroup {
        match self {
            Self::DeckAPlay
            | Self::DeckACue
            | Self::DeckAStop
            | Self::DeckASetCue
            | Self::DeckASync
            | Self::DeckAPfl
            | Self::DeckAKeyLock
            | Self::DeckAPitchDown
            | Self::DeckAPitchUp
            | Self::DeckAPitchReset => ShortcutGroup::DeckA,
            Self::DeckBPlay
            | Self::DeckBCue
            | Self::DeckBStop
            | Self::DeckBSetCue
            | Self::DeckBSync
            | Self::DeckBPfl
            | Self::DeckBKeyLock
            | Self::DeckBPitchDown
            | Self::DeckBPitchUp
            | Self::DeckBPitchReset => ShortcutGroup::DeckB,
            Self::CrossfaderA
            | Self::CrossfaderCenter
            | Self::CrossfaderB
            | Self::FocusSearch
            | Self::ToggleFullscreen
            | Self::OpenSettings => ShortcutGroup::MixerAndGeneral,
            Self::SamplePad1
            | Self::SamplePad2
            | Self::SamplePad3
            | Self::SamplePad4
            | Self::SamplePad5
            | Self::SamplePad6
            | Self::SamplePad7
            | Self::SamplePad8
            | Self::SampleStopAll
            | Self::ToggleMicTel
            | Self::ToggleMicDuck
            | Self::PanicFx => ShortcutGroup::SamplerAndMix,
        }
    }

    pub fn label_pt(self) -> &'static str {
        match self {
            Self::DeckAPlay | Self::DeckBPlay => "Play / Pausa",
            Self::DeckACue | Self::DeckBCue => "Cue (volta ao CUE e pausa)",
            Self::DeckAStop | Self::DeckBStop => "Stop (para e volta ao 00:00)",
            Self::DeckASetCue | Self::DeckBSetCue => "Marcar ponto CUE",
            Self::DeckASync | Self::DeckBSync => "Sync (igualar BPM ao outro deck)",
            Self::DeckAPfl | Self::DeckBPfl => "Pré-escuta no Fone (PFL)",
            Self::DeckAKeyLock | Self::DeckBKeyLock => "Alternar Key Lock / Vinil",
            Self::DeckAPitchDown | Self::DeckBPitchDown => "Pitch -0.5%",
            Self::DeckAPitchUp | Self::DeckBPitchUp => "Pitch +0.5%",
            Self::DeckAPitchReset | Self::DeckBPitchReset => "Resetar Pitch (0%)",
            Self::CrossfaderA => "Crossfader para Deck A",
            Self::CrossfaderCenter => "Crossfader Centro (50%)",
            Self::CrossfaderB => "Crossfader para Deck B",
            Self::FocusSearch => "Focar campo de Busca",
            Self::ToggleFullscreen => "Alternar Tela Cheia",
            Self::OpenSettings => "Abrir Configurações",
            Self::SamplePad1 => "Sample Pad 1",
            Self::SamplePad2 => "Sample Pad 2",
            Self::SamplePad3 => "Sample Pad 3",
            Self::SamplePad4 => "Sample Pad 4",
            Self::SamplePad5 => "Sample Pad 5",
            Self::SamplePad6 => "Sample Pad 6",
            Self::SamplePad7 => "Sample Pad 7",
            Self::SamplePad8 => "Sample Pad 8",
            Self::SampleStopAll => "Sampler: Parar Todos (Stop All)",
            Self::ToggleMicTel => "Mic Principal: Ligar/Desligar Voz Telefone",
            Self::ToggleMicDuck => "Mic Principal: Ligar/Desligar Auto-Ducking",
            Self::PanicFx => "PANIC FX (cortar caudas de Reverb/Delay)",
        }
    }

    pub fn get(self, cfg: &ShortcutsConfig) -> &ShortcutBinding {
        match self {
            Self::DeckAPlay => &cfg.deck_a_play,
            Self::DeckACue => &cfg.deck_a_cue,
            Self::DeckAStop => &cfg.deck_a_stop,
            Self::DeckASetCue => &cfg.deck_a_set_cue,
            Self::DeckASync => &cfg.deck_a_sync,
            Self::DeckAPfl => &cfg.deck_a_pfl,
            Self::DeckAKeyLock => &cfg.deck_a_key_lock,
            Self::DeckAPitchDown => &cfg.deck_a_pitch_down,
            Self::DeckAPitchUp => &cfg.deck_a_pitch_up,
            Self::DeckAPitchReset => &cfg.deck_a_pitch_reset,
            Self::DeckBPlay => &cfg.deck_b_play,
            Self::DeckBCue => &cfg.deck_b_cue,
            Self::DeckBStop => &cfg.deck_b_stop,
            Self::DeckBSetCue => &cfg.deck_b_set_cue,
            Self::DeckBSync => &cfg.deck_b_sync,
            Self::DeckBPfl => &cfg.deck_b_pfl,
            Self::DeckBKeyLock => &cfg.deck_b_key_lock,
            Self::DeckBPitchDown => &cfg.deck_b_pitch_down,
            Self::DeckBPitchUp => &cfg.deck_b_pitch_up,
            Self::DeckBPitchReset => &cfg.deck_b_pitch_reset,
            Self::CrossfaderA => &cfg.crossfader_a,
            Self::CrossfaderCenter => &cfg.crossfader_center,
            Self::CrossfaderB => &cfg.crossfader_b,
            Self::FocusSearch => &cfg.focus_search,
            Self::ToggleFullscreen => &cfg.toggle_fullscreen,
            Self::OpenSettings => &cfg.open_settings,
            Self::SamplePad1 => &cfg.sample_pad_1,
            Self::SamplePad2 => &cfg.sample_pad_2,
            Self::SamplePad3 => &cfg.sample_pad_3,
            Self::SamplePad4 => &cfg.sample_pad_4,
            Self::SamplePad5 => &cfg.sample_pad_5,
            Self::SamplePad6 => &cfg.sample_pad_6,
            Self::SamplePad7 => &cfg.sample_pad_7,
            Self::SamplePad8 => &cfg.sample_pad_8,
            Self::SampleStopAll => &cfg.sample_stop_all,
            Self::ToggleMicTel => &cfg.toggle_mic_tel,
            Self::ToggleMicDuck => &cfg.toggle_mic_duck,
            Self::PanicFx => &cfg.panic_fx,
        }
    }

    pub fn set(self, cfg: &mut ShortcutsConfig, binding: ShortcutBinding) {
        match self {
            Self::DeckAPlay => cfg.deck_a_play = binding,
            Self::DeckACue => cfg.deck_a_cue = binding,
            Self::DeckAStop => cfg.deck_a_stop = binding,
            Self::DeckASetCue => cfg.deck_a_set_cue = binding,
            Self::DeckASync => cfg.deck_a_sync = binding,
            Self::DeckAPfl => cfg.deck_a_pfl = binding,
            Self::DeckAKeyLock => cfg.deck_a_key_lock = binding,
            Self::DeckAPitchDown => cfg.deck_a_pitch_down = binding,
            Self::DeckAPitchUp => cfg.deck_a_pitch_up = binding,
            Self::DeckAPitchReset => cfg.deck_a_pitch_reset = binding,
            Self::DeckBPlay => cfg.deck_b_play = binding,
            Self::DeckBCue => cfg.deck_b_cue = binding,
            Self::DeckBStop => cfg.deck_b_stop = binding,
            Self::DeckBSetCue => cfg.deck_b_set_cue = binding,
            Self::DeckBSync => cfg.deck_b_sync = binding,
            Self::DeckBPfl => cfg.deck_b_pfl = binding,
            Self::DeckBKeyLock => cfg.deck_b_key_lock = binding,
            Self::DeckBPitchDown => cfg.deck_b_pitch_down = binding,
            Self::DeckBPitchUp => cfg.deck_b_pitch_up = binding,
            Self::DeckBPitchReset => cfg.deck_b_pitch_reset = binding,
            Self::CrossfaderA => cfg.crossfader_a = binding,
            Self::CrossfaderCenter => cfg.crossfader_center = binding,
            Self::CrossfaderB => cfg.crossfader_b = binding,
            Self::FocusSearch => cfg.focus_search = binding,
            Self::ToggleFullscreen => cfg.toggle_fullscreen = binding,
            Self::OpenSettings => cfg.open_settings = binding,
            Self::SamplePad1 => cfg.sample_pad_1 = binding,
            Self::SamplePad2 => cfg.sample_pad_2 = binding,
            Self::SamplePad3 => cfg.sample_pad_3 = binding,
            Self::SamplePad4 => cfg.sample_pad_4 = binding,
            Self::SamplePad5 => cfg.sample_pad_5 = binding,
            Self::SamplePad6 => cfg.sample_pad_6 = binding,
            Self::SamplePad7 => cfg.sample_pad_7 = binding,
            Self::SamplePad8 => cfg.sample_pad_8 = binding,
            Self::SampleStopAll => cfg.sample_stop_all = binding,
            Self::ToggleMicTel => cfg.toggle_mic_tel = binding,
            Self::ToggleMicDuck => cfg.toggle_mic_duck = binding,
            Self::PanicFx => cfg.panic_fx = binding,
        }
    }

    pub fn default_binding(self) -> ShortcutBinding {
        self.get(&ShortcutsConfig::default()).clone()
    }
}

fn default_lufs_target() -> f32 {
    -14.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppConfig {
    pub audio: AudioConfig,
    pub automix: AutomixConfig,
    pub played_threshold_secs: f32,
    pub music_folders: Vec<String>,
    #[serde(default = "default_ui_font_scale")]
    pub ui_font_scale: f32,
    #[serde(default)]
    pub last_hd_folder: Option<String>,
    #[serde(default)]
    pub cache_dir: Option<String>,
    #[serde(default = "default_pitch_range_pct")]
    pub default_pitch_range_pct: f32,
    #[serde(default = "default_true")]
    pub default_key_lock: bool,
    #[serde(default)]
    pub start_fullscreen: bool,
    #[serde(default = "default_true")]
    pub auto_analyze_bpm: bool,
    #[serde(default)]
    pub auto_lufs_normalize: bool,
    #[serde(default = "default_lufs_target")]
    pub lufs_target: f32,
    #[serde(default = "default_true")]
    pub sideview_open: bool,
    #[serde(default)]
    pub sampler: crate::audio::sampler::SamplerConfig,
    #[serde(default)]
    pub minimix: crate::audio::minimix::MiniMixConfig,
    #[serde(default)]
    pub shortcuts: ShortcutsConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            audio: AudioConfig::default(),
            automix: AutomixConfig::default(),
            played_threshold_secs: 12.0,
            music_folders: Vec::new(),
            ui_font_scale: default_ui_font_scale(),
            last_hd_folder: None,
            cache_dir: None,
            default_pitch_range_pct: default_pitch_range_pct(),
            default_key_lock: true,
            start_fullscreen: false,
            auto_analyze_bpm: true,
            auto_lufs_normalize: false,
            lufs_target: default_lufs_target(),
            sideview_open: true,
            sampler: crate::audio::sampler::SamplerConfig::default(),
            minimix: crate::audio::minimix::MiniMixConfig::default(),
            shortcuts: ShortcutsConfig::default(),
        }
    }
}

pub fn data_dir() -> PathBuf {
    let base = dirs::data_local_dir()
        .map(|d| d.join("RustDJ"))
        .unwrap_or_else(|| PathBuf::from("./rustdj_data"));
    if let Err(err) = fs::create_dir_all(&base) {
        log::warn!("Falha ao criar diretório de dados {:?}: {err}", base);
        let fallback = PathBuf::from("./rustdj_data");
        let _ = fs::create_dir_all(&fallback);
        return fallback;
    }
    base
}

pub fn default_cache_dir() -> PathBuf {
    let dir = data_dir().join("cache");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn resolved_cache_dir(cfg: &AppConfig) -> PathBuf {
    if let Some(custom) = &cfg.cache_dir
        && !custom.trim().is_empty()
    {
        let p = PathBuf::from(custom.trim());
        if fs::create_dir_all(&p).is_ok() {
            return p;
        }
    }
    default_cache_dir()
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

pub fn db_path_for(cfg: &AppConfig) -> PathBuf {
    resolved_cache_dir(cfg).join("library.db")
}

#[allow(dead_code)]
pub fn db_path() -> PathBuf {
    default_cache_dir().join("library.db")
}

impl AppConfig {
    pub fn load() -> Self {
        let path = config_path();
        let mut cfg = match fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|err| {
                log::warn!("Configuração inválida em {:?}, usando padrão: {err}", path);
                Self::default()
            }),
            Err(_) => Self::default(),
        };
        cfg.sampler.ensure_valid();
        cfg.minimix.ensure_valid();
        cfg
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        fs::write(path, json)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_config_json_uses_new_defaults() {
        let legacy_json = r#"{
            "audio": {
                "preferred_host": "ASIO",
                "device_id": null,
                "sample_rate": 48000,
                "buffer_size": 256,
                "routing": { "StereoMaster": { "left": 0, "right": 1 } }
            },
            "automix": {
                "crossfade_secs": 6.0,
                "trigger_remaining_secs": 7.0,
                "sync_bpm": true,
                "skip_played": true,
                "loop_playlist": false
            },
            "played_threshold_secs": 20.0,
            "music_folders": ["C:\\Musicas"]
        }"#;

        let mut cfg: AppConfig = serde_json::from_str(legacy_json).expect("legacy json");
        cfg.sampler.ensure_valid();
        cfg.minimix.ensure_valid();
        assert!((cfg.ui_font_scale - 1.0).abs() < f32::EPSILON);
        assert!(cfg.last_hd_folder.is_none());
        assert_eq!(cfg.music_folders, vec!["C:\\Musicas"]);
        assert!((cfg.default_pitch_range_pct - 16.0).abs() < f32::EPSILON);
        assert!(cfg.default_key_lock);
        assert!(!cfg.start_fullscreen);
        assert!(cfg.auto_analyze_bpm);
        assert!(!cfg.auto_lufs_normalize);
        assert!((cfg.lufs_target - (-14.0)).abs() < f32::EPSILON);
        assert!(!cfg.audio.enable_live_input);
        assert!(cfg.sideview_open);
        assert_eq!(cfg.sampler.pads.len(), crate::audio::sampler::TOTAL_SAMPLER_PADS);
        assert_eq!(cfg.minimix.channels.len(), crate::audio::minimix::MINIMIX_STRIPS);
        assert_eq!(cfg.shortcuts.deck_a_play, ShortcutBinding::key("Q"));
        assert_eq!(cfg.shortcuts.focus_search, ShortcutBinding::ctrl("F"));
        assert_eq!(cfg.shortcuts.toggle_fullscreen, ShortcutBinding::key("F11"));
        assert_eq!(cfg.shortcuts.sample_pad_1, ShortcutBinding::key("F1"));
        assert_eq!(cfg.shortcuts.panic_fx, ShortcutBinding::key("F12"));
    }

    #[test]
    fn shortcut_binding_display_and_roundtrip() {
        let mut sc = ShortcutsConfig::default();
        assert_eq!(sc.focus_search.display_label(), "Ctrl + F");
        assert_eq!(sc.crossfader_a.display_label(), "←");
        assert_eq!(ShortcutBinding::empty().display_label(), "Sem atalho");

        ShortcutAction::DeckAPlay.set(&mut sc, ShortcutBinding::key("Space"));
        assert_eq!(
            ShortcutAction::DeckAPlay.get(&sc).display_label(),
            "Espaço"
        );
        let json = serde_json::to_string(&sc).unwrap();
        let parsed: ShortcutsConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, sc);
    }

    #[test]
    fn default_audio_config_avoids_forced_asio_on_first_run() {
        let cfg = AudioConfig::default();
        assert_ne!(cfg.preferred_host.as_deref(), Some("ASIO"));
    }
}
