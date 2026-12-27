use crate::audio::AudioEngine;
use crate::audio::devices::{asio_compiled_in, default_internal_audio_config};
use crate::config::{
    AppConfig, AudioConfig, ChannelRouting, ShortcutAction, ShortcutBinding, ShortcutGroup,
    ShortcutsConfig, db_path_for,
};
use crate::ui::theme::{
    BG_ELEVATED, BG_INPUT, BORDER_SUBTLE, DARK_TEXT_ON_ACCENT, DECK_A, DECK_B_TEXT, KEY_LOCK_GREEN,
    TEXT_MUTED, TEXT_PRIMARY, WARN_RED, slider_reset_on_double_click,
};
use egui::{Align, Button, Color32, Frame, Key, Layout, RichText, ScrollArea, Slider, Stroke, Vec2};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    Audio,
    Shortcuts,
    General,
    Library,
}

impl SettingsTab {
    fn label(self) -> &'static str {
        match self {
            Self::Audio => "Áudio",
            Self::Shortcuts => "Atalhos",
            Self::General => "Geral",
            Self::Library => "Biblioteca",
        }
    }
}

#[derive(Default)]
pub struct SettingsOutcome {
    pub apply_audio: Option<AudioConfig>,
    pub config_changed: bool,
    pub font_scale_changed: bool,
    pub apply_pitch_range_to_decks: bool,
    pub add_music_folder: bool,
    pub remove_music_folder: Option<String>,
    pub rescan_folders: bool,
    pub prune_missing_tracks: bool,
    pub clear_library_cache: bool,
    pub lufs_config_changed: bool,
}

pub fn key_from_code(code: &str) -> Option<Key> {
    Some(match code {
        "A" => Key::A,
        "B" => Key::B,
        "C" => Key::C,
        "D" => Key::D,
        "E" => Key::E,
        "F" => Key::F,
        "G" => Key::G,
        "H" => Key::H,
        "I" => Key::I,
        "J" => Key::J,
        "K" => Key::K,
        "L" => Key::L,
        "M" => Key::M,
        "N" => Key::N,
        "O" => Key::O,
        "P" => Key::P,
        "Q" => Key::Q,
        "R" => Key::R,
        "S" => Key::S,
        "T" => Key::T,
        "U" => Key::U,
        "V" => Key::V,
        "W" => Key::W,
        "X" => Key::X,
        "Y" => Key::Y,
        "Z" => Key::Z,
        "0" => Key::Num0,
        "1" => Key::Num1,
        "2" => Key::Num2,
        "3" => Key::Num3,
        "4" => Key::Num4,
        "5" => Key::Num5,
        "6" => Key::Num6,
        "7" => Key::Num7,
        "8" => Key::Num8,
        "9" => Key::Num9,
        "F1" => Key::F1,
        "F2" => Key::F2,
        "F3" => Key::F3,
        "F4" => Key::F4,
        "F5" => Key::F5,
        "F6" => Key::F6,
        "F7" => Key::F7,
        "F8" => Key::F8,
        "F9" => Key::F9,
        "F10" => Key::F10,
        "F11" => Key::F11,
        "F12" => Key::F12,
        "Space" => Key::Space,
        "Enter" => Key::Enter,
        "Tab" => Key::Tab,
        "Backspace" => Key::Backspace,
        "Insert" => Key::Insert,
        "Delete" => Key::Delete,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "ArrowUp" => Key::ArrowUp,
        "ArrowDown" => Key::ArrowDown,
        "ArrowLeft" => Key::ArrowLeft,
        "ArrowRight" => Key::ArrowRight,
        "Minus" => Key::Minus,
        "Equals" => Key::Equals,
        "Comma" => Key::Comma,
        "Period" => Key::Period,
        "Slash" => Key::Slash,
        _ => return None,
    })
}

pub fn key_to_code(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::A => "A",
        Key::B => "B",
        Key::C => "C",
        Key::D => "D",
        Key::E => "E",
        Key::F => "F",
        Key::G => "G",
        Key::H => "H",
        Key::I => "I",
        Key::J => "J",
        Key::K => "K",
        Key::L => "L",
        Key::M => "M",
        Key::N => "N",
        Key::O => "O",
        Key::P => "P",
        Key::Q => "Q",
        Key::R => "R",
        Key::S => "S",
        Key::T => "T",
        Key::U => "U",
        Key::V => "V",
        Key::W => "W",
        Key::X => "X",
        Key::Y => "Y",
        Key::Z => "Z",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::F1 => "F1",
        Key::F2 => "F2",
        Key::F3 => "F3",
        Key::F4 => "F4",
        Key::F5 => "F5",
        Key::F6 => "F6",
        Key::F7 => "F7",
        Key::F8 => "F8",
        Key::F9 => "F9",
        Key::F10 => "F10",
        Key::F11 => "F11",
        Key::F12 => "F12",
        Key::Space => "Space",
        Key::Enter => "Enter",
        Key::Tab => "Tab",
        Key::Backspace => "Backspace",
        Key::Insert => "Insert",
        Key::Delete => "Delete",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::ArrowUp => "ArrowUp",
        Key::ArrowDown => "ArrowDown",
        Key::ArrowLeft => "ArrowLeft",
        Key::ArrowRight => "ArrowRight",
        Key::Minus => "Minus",
        Key::Equals => "Equals",
        Key::Comma => "Comma",
        Key::Period => "Period",
        Key::Slash => "Slash",
        _ => return None,
    })
}

pub fn shortcut_triggered(ctx: &egui::Context, binding: &ShortcutBinding) -> bool {
    let Some(target_key) = key_from_code(&binding.key) else {
        return false;
    };
    ctx.input(|i| {
        i.events.iter().any(|ev| {
            if let egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } = ev
            {
                let ctrl_match = (modifiers.ctrl || modifiers.command) == binding.ctrl;
                let shift_match = modifiers.shift == binding.shift;
                let alt_match = modifiers.alt == binding.alt;
                *key == target_key && ctrl_match && shift_match && alt_match
            } else {
                false
            }
        })
    })
}

pub fn shortcut_released(ctx: &egui::Context, binding: &ShortcutBinding) -> bool {
    let Some(target_key) = key_from_code(&binding.key) else {
        return false;
    };
    ctx.input(|i| {
        i.events.iter().any(|ev| {
            matches!(
                ev,
                egui::Event::Key {
                    key,
                    pressed: false,
                    ..
                } if *key == target_key
            )
        })
    })
}

fn capture_key_event(ctx: &egui::Context) -> Option<Option<ShortcutBinding>> {
    ctx.input(|i| {
        for ev in &i.events {
            if let egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } = ev
            {
                if *key == Key::Escape {
                    return Some(None);
                }
                if let Some(code) = key_to_code(*key) {
                    return Some(Some(ShortcutBinding {
                        key: code.to_string(),
                        ctrl: modifiers.ctrl || modifiers.command,
                        shift: modifiers.shift,
                        alt: modifiers.alt,
                    }));
                }
            }
        }
        None
    })
}

pub struct AudioSettingsModal {
    pub open: bool,
    pub active_tab: SettingsTab,
    pub draft: AudioConfig,
    capturing_action: Option<ShortcutAction>,
    confirm_clear_cache: bool,
}

impl AudioSettingsModal {
    pub fn new(current: &AudioConfig) -> Self {
        Self {
            open: false,
            active_tab: SettingsTab::Audio,
            draft: current.clone(),
            capturing_action: None,
            confirm_clear_cache: false,
        }
    }

    pub fn open_with(&mut self, current: &AudioConfig) {
        self.open_tab(current, self.active_tab);
    }

    pub fn open_tab(&mut self, current: &AudioConfig, tab: SettingsTab) {
        self.draft = current.clone();
        self.active_tab = tab;
        self.capturing_action = None;
        self.confirm_clear_cache = false;
        self.open = true;
    }

    pub fn is_capturing_shortcut(&self) -> bool {
        self.open && self.capturing_action.is_some()
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        audio: &mut AudioEngine,
        config: &mut AppConfig,
        total_tracks_count: usize,
        ram_cache_count: usize,
        pending_analysis: usize,
    ) -> SettingsOutcome {
        let mut outcome = SettingsOutcome::default();
        if !self.open {
            self.capturing_action = None;
            self.confirm_clear_cache = false;
            return outcome;
        }

        // Capture a shortcut key before rendering controls so ESC cancels cleanly
        if let Some(action) = self.capturing_action
            && let Some(captured) = capture_key_event(ctx)
        {
            if let Some(new_binding) = captured {
                // Remove duplicate binding from any other action to avoid accidental conflicts
                for &other in ShortcutAction::ALL {
                    if other != action && other.get(&config.shortcuts) == &new_binding {
                        other.set(&mut config.shortcuts, ShortcutBinding::empty());
                    }
                }
                action.set(&mut config.shortcuts, new_binding);
                outcome.config_changed = true;
            }
            self.capturing_action = None;
        }

        let mut keep_open = self.open;
        let mut close_modal = false;

        egui::Window::new("⚙ Configurações")
            .open(&mut keep_open)
            .resizable(false)
            .collapsible(false)
            .default_width(600.0)
            .show(ctx, |ui| {
                // Top tab bar
                ui.horizontal(|ui| {
                    for tab in [
                        SettingsTab::Audio,
                        SettingsTab::Shortcuts,
                        SettingsTab::General,
                        SettingsTab::Library,
                    ] {
                        let selected = self.active_tab == tab;
                        let fill = if selected { DECK_A } else { BG_ELEVATED };
                        let fg = if selected {
                            DARK_TEXT_ON_ACCENT
                        } else {
                            TEXT_PRIMARY
                        };
                        if ui
                            .add(
                                Button::new(RichText::new(tab.label()).strong().color(fg))
                                    .fill(fill)
                                    .min_size(Vec2::new(112.0, 28.0)),
                            )
                            .clicked()
                        {
                            self.active_tab = tab;
                            self.capturing_action = None;
                            self.confirm_clear_cache = false;
                        }
                    }
                });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                match self.active_tab {
                    SettingsTab::Audio => {
                        self.draw_audio_tab(ui, audio, &mut outcome, &mut close_modal);
                    }
                    SettingsTab::Shortcuts => {
                        self.draw_shortcuts_tab(ui, config, &mut outcome, &mut close_modal);
                    }
                    SettingsTab::General => {
                        self.draw_general_tab(ui, config, &mut outcome, &mut close_modal);
                    }
                    SettingsTab::Library => {
                        self.draw_library_tab(
                            ui,
                            config,
                            total_tracks_count,
                            ram_cache_count,
                            pending_analysis,
                            &mut outcome,
                            &mut close_modal,
                        );
                    }
                }
            });

        if close_modal {
            keep_open = false;
        }
        self.open = keep_open;
        if !self.open {
            self.capturing_action = None;
            self.confirm_clear_cache = false;
        }
        outcome
    }

    fn draw_audio_tab(
        &mut self,
        ui: &mut egui::Ui,
        audio: &mut AudioEngine,
        outcome: &mut SettingsOutcome,
        close_modal: &mut bool,
    ) {
        // Active status banner
        Frame::new()
            .fill(BG_INPUT)
            .stroke(Stroke::new(
                1.0_f32,
                if audio.status.active {
                    if audio.status.is_asio {
                        KEY_LOCK_GREEN
                    } else {
                        DECK_A
                    }
                } else {
                    WARN_RED
                },
            ))
            .corner_radius(8.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if audio.status.active {
                        let badge = if audio.status.is_asio {
                            "ASIO ATIVO"
                        } else if audio.status.fallback_used {
                            "PLACA INTERNA (AUTO)"
                        } else {
                            audio.status.host_name.as_str()
                        };
                        let col = if audio.status.is_asio {
                            KEY_LOCK_GREEN
                        } else {
                            DECK_A
                        };
                        ui.label(RichText::new(badge).strong().color(col));
                        ui.label(
                            RichText::new(format!(
                                "{} • {} Hz • {} smp ({:.1} ms) • {} ch",
                                audio.status.device_name,
                                audio.status.sample_rate,
                                audio.status.buffer_size,
                                audio.status.latency_ms,
                                audio.status.channels
                            ))
                            .color(TEXT_PRIMARY),
                        );
                    } else {
                        ui.label(RichText::new("ÁUDIO OFFLINE").strong().color(WARN_RED));
                        if let Some(err) = &audio.status.error_message {
                            ui.label(RichText::new(err).color(TEXT_MUTED));
                        }
                    }
                });
            });

        ui.add_space(8.0);

        ui.horizontal_wrapped(|ui| {
            if ui
                .button("↻ Atualizar Drivers (Rescan)")
                .on_hover_text("Procura placas de som e drivers ASIO conectados")
                .clicked()
            {
                audio.rescan_devices(&self.draft);
            }
            if ui
                .button("Placa Interna (Padrão)")
                .on_hover_text("Seleciona automaticamente a placa de som interna do notebook")
                .clicked()
            {
                if audio.cached_devices.is_empty() {
                    audio.rescan_devices(&self.draft);
                }
                self.draft = default_internal_audio_config(&audio.cached_devices);
            }
            let asio_count = audio.cached_devices.iter().filter(|d| d.is_asio).count();
            let info = if asio_compiled_in() {
                if audio.asio_scanned {
                    format!("Drivers ASIO: {asio_count}")
                } else {
                    "ASIO: clique em 'Atualizar Drivers' para escanear".to_string()
                }
            } else if cfg!(target_os = "windows") {
                "Sem recurso ASIO".to_string()
            } else {
                "Linux/macOS (ASIO no Windows)".to_string()
            };
            ui.label(RichText::new(info).color(TEXT_MUTED));
        });

        ui.add_space(6.0);

        // Collect unique hosts
        let hosts: Vec<String> = {
            let mut set = BTreeSet::new();
            let mut ordered = Vec::new();
            for d in &audio.cached_devices {
                if set.insert(d.host_name.clone()) {
                    ordered.push(d.host_name.clone());
                }
            }
            ordered
        };

        let saved_host_missing = self
            .draft
            .preferred_host
            .as_ref()
            .is_some_and(|h| !hosts.contains(h));
        let selected_host = self
            .draft
            .preferred_host
            .clone()
            .filter(|h| hosts.contains(h))
            .or_else(|| hosts.first().cloned())
            .unwrap_or_else(|| "Padrão".to_string());

        // Host selector
        ui.horizontal(|ui| {
            ui.label("Driver / API:");
            let host_display = if saved_host_missing {
                format!(
                    "{} (desconectado)",
                    self.draft.preferred_host.as_deref().unwrap_or("—")
                )
            } else if selected_host.eq_ignore_ascii_case("ASIO") {
                "ASIO (Baixa Latência)".to_string()
            } else {
                selected_host.clone()
            };
            egui::ComboBox::from_id_salt("audio_host_combo")
                .selected_text(host_display)
                .width(300.0)
                .show_ui(ui, |ui| {
                    for h in &hosts {
                        let label = if h.eq_ignore_ascii_case("ASIO") {
                            "ASIO (Recomendado • Baixa Latência)"
                        } else {
                            h.as_str()
                        };
                        if ui
                            .selectable_label(
                                self.draft.preferred_host.as_deref() == Some(h.as_str()),
                                label,
                            )
                            .clicked()
                        {
                            self.draft.preferred_host = Some(h.clone());
                            if let Some(first_dev) =
                                audio.cached_devices.iter().find(|d| d.host_name == *h)
                            {
                                self.draft.device_id = Some(first_dev.device_id.clone());
                                if !first_dev.supported_sample_rates.is_empty()
                                    && !first_dev
                                        .supported_sample_rates
                                        .contains(&self.draft.sample_rate)
                                {
                                    self.draft.sample_rate = if first_dev
                                        .supported_sample_rates
                                        .contains(&48_000)
                                    {
                                        48_000
                                    } else if first_dev
                                        .supported_sample_rates
                                        .contains(&44_100)
                                    {
                                        44_100
                                    } else {
                                        first_dev.supported_sample_rates[0]
                                    };
                                }
                                if first_dev.max_output_channels < 4
                                    && matches!(
                                        self.draft.routing,
                                        ChannelRouting::MultiChannel { .. }
                                    )
                                {
                                    self.draft.routing =
                                        ChannelRouting::StereoMaster { left: 0, right: 1 };
                                }
                            } else {
                                self.draft.device_id = None;
                            }
                        }
                    }
                });
        });

        // Device selector filtered by host
        let host_devices: Vec<_> = audio
            .cached_devices
            .iter()
            .filter(|d| d.host_name == selected_host)
            .collect();

        let current_dev = host_devices
            .iter()
            .find(|d| Some(&d.device_id) == self.draft.device_id.as_ref())
            .or_else(|| host_devices.first())
            .copied();

        ui.horizontal(|ui| {
            ui.label("Dispositivo:  ");
            let dev_label = current_dev
                .map(|d| {
                    if d.max_input_channels > 0 {
                        format!(
                            "{} ({} IN / {} OUT)",
                            d.display_name, d.max_input_channels, d.max_output_channels
                        )
                    } else {
                        format!("{} ({} ch)", d.display_name, d.max_output_channels)
                    }
                })
                .unwrap_or_else(|| "Nenhum dispositivo encontrado".to_string());
            egui::ComboBox::from_id_salt("audio_device_combo")
                .selected_text(dev_label)
                .width(340.0)
                .show_ui(ui, |ui| {
                    for d in &host_devices {
                        let tag = if d.is_flow8_like { " ★ FLOW 8" } else { "" };
                        let label = if d.max_input_channels > 0 {
                            format!(
                                "{}{tag} ({} IN / {} OUT • {} Hz)",
                                d.display_name,
                                d.max_input_channels,
                                d.max_output_channels,
                                d.default_sample_rate
                            )
                        } else {
                            format!(
                                "{}{tag} ({} OUT • {} Hz)",
                                d.display_name, d.max_output_channels, d.default_sample_rate
                            )
                        };
                        if ui
                            .selectable_label(
                                self.draft.device_id.as_deref() == Some(d.device_id.as_str()),
                                label,
                            )
                            .clicked()
                        {
                            self.draft.device_id = Some(d.device_id.clone());
                            if !d.supported_sample_rates.contains(&self.draft.sample_rate) {
                                self.draft.sample_rate = d.default_sample_rate;
                            }
                        }
                    }
                });
        });

        // 1-click preset button when a FLOW 8 / multi-input ASIO device is detected
        if let Some(flow8) = audio
            .cached_devices
            .iter()
            .find(|d| d.is_flow8_like || (d.is_asio && d.max_input_channels >= 8))
            .cloned()
        {
            ui.add_space(4.0);
            if ui
                .add(
                    Button::new(
                        RichText::new(format!(
                            "⚡ Configurar FLOW 8 Automático ({} • 48 kHz • 128 smp • PA 1/2 + Fone 3/4)",
                            flow8.display_name
                        ))
                        .strong()
                        .color(DARK_TEXT_ON_ACCENT),
                    )
                    .fill(KEY_LOCK_GREEN),
                )
                .clicked()
            {
                self.draft.preferred_host = Some(flow8.host_name);
                self.draft.device_id = Some(flow8.device_id);
                self.draft.sample_rate = 48_000;
                self.draft.buffer_size = 128;
                self.draft.enable_live_input = true;
                self.draft.routing = if flow8.max_output_channels >= 4 {
                    ChannelRouting::MultiChannel {
                        master_pair: (0, 1),
                        cue_pair: (2, 3),
                    }
                } else {
                    ChannelRouting::StereoMaster { left: 0, right: 1 }
                };
            }
        }

        // Sample rate & Buffer size
        let supported_rates = current_dev
            .map(|d| d.supported_sample_rates.clone())
            .unwrap_or_else(|| vec![44_100, 48_000]);

        ui.horizontal(|ui| {
            ui.label("Taxa (Hz):    ");
            egui::ComboBox::from_id_salt("audio_sr_combo")
                .selected_text(format!("{} Hz", self.draft.sample_rate))
                .width(120.0)
                .show_ui(ui, |ui| {
                    for sr in supported_rates {
                        ui.selectable_value(&mut self.draft.sample_rate, sr, format!("{sr} Hz"));
                    }
                });

            ui.label("Buffer:");
            egui::ComboBox::from_id_salt("audio_buf_combo")
                .selected_text(format!("{} smp", self.draft.buffer_size))
                .width(125.0)
                .show_ui(ui, |ui| {
                    for &sz in &[64u32, 128, 256, 512, 1024] {
                        let ms = sz as f32 / self.draft.sample_rate.max(1) as f32 * 1000.0;
                        ui.selectable_value(
                            &mut self.draft.buffer_size,
                            sz,
                            format!("{sz} smp ({ms:.1} ms)"),
                        );
                    }
                });
        });

        // Channel routing (Master + Headphone Cue)
        let max_ch = current_dev.map(|d| d.max_output_channels).unwrap_or(2);
        ui.horizontal(|ui| {
            ui.label("Roteamento:  ");
            egui::ComboBox::from_id_salt("audio_routing_combo")
                .selected_text(self.draft.routing.label_pt())
                .width(340.0)
                .show_ui(ui, |ui| {
                    let stereo = ChannelRouting::StereoMaster { left: 0, right: 1 };
                    ui.selectable_value(&mut self.draft.routing, stereo.clone(), stereo.label_pt());
                    if max_ch >= 2 {
                        let split = ChannelRouting::SplitMono {
                            master_ch: 0,
                            cue_ch: 1,
                        };
                        ui.selectable_value(&mut self.draft.routing, split.clone(), split.label_pt());
                    }
                    if max_ch >= 4 {
                        let multi = ChannelRouting::MultiChannel {
                            master_pair: (0, 1),
                            cue_pair: (2, 3),
                        };
                        ui.selectable_value(&mut self.draft.routing, multi.clone(), multi.label_pt());
                    }
                });
        });

        ui.add_space(4.0);
        ui.checkbox(
            &mut self.draft.enable_live_input,
            "Ativar Entrada Ao Vivo (Mini Mix / FLOW 8 Full-Duplex no mesmo driver ASIO)",
        );

        if self.draft.enable_live_input && !selected_host.eq_ignore_ascii_case("ASIO") {
            let in_devs: Vec<_> = audio
                .cached_input_devices
                .iter()
                .filter(|d| d.host_name == selected_host)
                .collect();
            if !in_devs.is_empty() {
                let cur_in_lbl = self
                    .draft
                    .input_device_id
                    .as_deref()
                    .and_then(|id| in_devs.iter().find(|d| d.device_id == id))
                    .map(|d| format!("{} ({} IN)", d.display_name, d.max_input_channels))
                    .unwrap_or_else(|| "Entrada padrão do sistema".to_string());
                ui.horizontal(|ui| {
                    ui.label("Entrada:      ");
                    egui::ComboBox::from_id_salt("audio_input_combo")
                        .selected_text(cur_in_lbl)
                        .width(340.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.draft.input_device_id,
                                None,
                                "Entrada padrão do sistema",
                            );
                            for d in in_devs {
                                let lbl = format!(
                                    "{} ({} IN • {} Hz)",
                                    d.display_name, d.max_input_channels, d.default_sample_rate
                                );
                                ui.selectable_value(
                                    &mut self.draft.input_device_id,
                                    Some(d.device_id.clone()),
                                    lbl,
                                );
                            }
                        });
                });
            }
        }

        if audio.status.input_active {
            ui.label(
                RichText::new(format!(
                    "● Entrada ativa: {} ({} IN){}",
                    audio.status.input_device_name.as_deref().unwrap_or("—"),
                    audio.status.input_channels,
                    if audio.status.duplex_shared_asio {
                        " • ASIO Full-Duplex Compartilhado"
                    } else {
                        ""
                    }
                ))
                .color(KEY_LOCK_GREEN),
            );
        } else if let Some(err) = &audio.status.input_error {
            ui.label(RichText::new(format!("Aviso entrada: {err}")).color(WARN_RED));
        }

        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "Dica FLOW 8: coloque a mesa em MENU → USB-MODE → RECORDING (10 IN / 4 OUT @ 48 kHz). \
                 Use buffer 128 smp em Core i3. No modo INSERT, deixe o fader físico do canal zerado (-∞) \
                 para sair só o áudio com FX (ex.: Voz de Telefone 100%).",
            )
            .color(TEXT_MUTED),
        );

        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(
                    Button::new(
                        RichText::new("Aplicar e Salvar")
                            .strong()
                            .color(DARK_TEXT_ON_ACCENT),
                    )
                    .fill(KEY_LOCK_GREEN)
                    .min_size(Vec2::new(140.0, 30.0)),
                )
                .clicked()
            {
                audio.reconfigure(&self.draft);
                outcome.apply_audio = Some(self.draft.clone());
                *close_modal = true;
            }
            if ui
                .add(Button::new("Fechar").min_size(Vec2::new(90.0, 30.0)))
                .clicked()
            {
                *close_modal = true;
            }
        });
    }

    fn draw_shortcuts_tab(
        &mut self,
        ui: &mut egui::Ui,
        config: &mut AppConfig,
        outcome: &mut SettingsOutcome,
        close_modal: &mut bool,
    ) {
        if let Some(cap) = self.capturing_action {
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(31, 168, 224, 34))
                .stroke(Stroke::new(1.0_f32, DECK_A))
                .corner_radius(6.0)
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Pressione a nova tecla para '{}' (ESC para cancelar)...",
                                cap.label_pt()
                            ))
                            .strong()
                            .color(DECK_A),
                        );
                    });
                });
            ui.add_space(6.0);
        } else {
            ui.label(
                RichText::new(
                    "Clique em 'Definir' e pressione a tecla desejada (aceita Ctrl/Shift/Alt). \
                     Os atalhos são pausados automaticamente enquanto você digita na busca.",
                )
                .color(TEXT_MUTED),
            );
            ui.add_space(6.0);
        }

        ScrollArea::vertical()
            .id_salt("settings_shortcuts_scroll")
            .max_height(360.0)
            .show(ui, |ui| {
                for group in [
                    ShortcutGroup::DeckA,
                    ShortcutGroup::DeckB,
                    ShortcutGroup::MixerAndGeneral,
                    ShortcutGroup::SamplerAndMix,
                ] {
                    let group_col = match group {
                        ShortcutGroup::DeckA => DECK_A,
                        ShortcutGroup::DeckB => DECK_B_TEXT,
                        ShortcutGroup::MixerAndGeneral => KEY_LOCK_GREEN,
                        ShortcutGroup::SamplerAndMix => crate::ui::theme::WARN_AMBER,
                    };
                    ui.add_space(4.0);
                    ui.label(RichText::new(group.title()).strong().color(group_col));
                    ui.add_space(2.0);

                    Frame::new()
                        .fill(BG_INPUT)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .corner_radius(7.0)
                        .inner_margin(Vec2::new(8.0, 5.0))
                        .show(ui, |ui| {
                            for &action in ShortcutAction::ALL {
                                if action.group() != group {
                                    continue;
                                }
                                let binding = action.get(&config.shortcuts).clone();
                                let is_cap = self.capturing_action == Some(action);

                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(action.label_pt()).color(TEXT_PRIMARY));

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                Button::new(RichText::new("↻").size(12.0))
                                                    .min_size(Vec2::new(26.0, 22.0)),
                                            )
                                            .on_hover_text("Restaurar tecla padrão desta ação")
                                            .clicked()
                                        {
                                            action.set(&mut config.shortcuts, action.default_binding());
                                            self.capturing_action = None;
                                            outcome.config_changed = true;
                                        }

                                        if ui
                                            .add_enabled(
                                                !binding.is_empty(),
                                                Button::new(RichText::new("✖").size(11.5))
                                                    .min_size(Vec2::new(26.0, 22.0)),
                                            )
                                            .on_hover_text("Remover este atalho")
                                            .clicked()
                                        {
                                            action.set(&mut config.shortcuts, ShortcutBinding::empty());
                                            self.capturing_action = None;
                                            outcome.config_changed = true;
                                        }

                                        let btn_txt = if is_cap {
                                            "Pressione tecla..."
                                        } else {
                                            "Definir"
                                        };
                                        let btn_fill = if is_cap { DECK_A } else { BG_ELEVATED };
                                        let btn_fg = if is_cap {
                                            DARK_TEXT_ON_ACCENT
                                        } else {
                                            TEXT_PRIMARY
                                        };
                                        if ui
                                            .add(
                                                Button::new(
                                                    RichText::new(btn_txt).strong().color(btn_fg),
                                                )
                                                .fill(btn_fill)
                                                .min_size(Vec2::new(72.0, 22.0)),
                                            )
                                            .clicked()
                                        {
                                            self.capturing_action = if is_cap {
                                                None
                                            } else {
                                                Some(action)
                                            };
                                        }

                                        let key_col = if binding.is_empty() {
                                            TEXT_MUTED
                                        } else {
                                            group_col
                                        };
                                        Frame::new()
                                            .fill(BG_ELEVATED)
                                            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                            .corner_radius(5.0)
                                            .inner_margin(Vec2::new(8.0, 2.0))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(binding.display_label())
                                                        .monospace()
                                                        .strong()
                                                        .color(key_col),
                                                );
                                            });
                                    });
                                });
                            }
                        });
                }
            });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui
                .add(
                    Button::new(RichText::new("↻ Restaurar Padrões").strong())
                        .min_size(Vec2::new(150.0, 28.0)),
                )
                .on_hover_text("Restaura todas as teclas de atalho para o padrão do RustDJ")
                .clicked()
            {
                config.shortcuts = ShortcutsConfig::default();
                self.capturing_action = None;
                outcome.config_changed = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(Button::new("Fechar").min_size(Vec2::new(90.0, 28.0)))
                    .clicked()
                {
                    *close_modal = true;
                }
            });
        });
    }

    fn draw_general_tab(
        &mut self,
        ui: &mut egui::Ui,
        config: &mut AppConfig,
        outcome: &mut SettingsOutcome,
        close_modal: &mut bool,
    ) {
        // Interface section
        ui.label(RichText::new("INTERFACE").strong().color(DECK_A));
        Frame::new()
            .fill(BG_INPUT)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(7.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Tamanho das letras:");
                    ui.spacing_mut().slider_width = 160.0;
                    let mut scale = config.ui_font_scale.clamp(0.85, 1.35);
                    let resp = ui
                        .add(Slider::new(&mut scale, 0.85..=1.35).show_value(false).step_by(0.02))
                        .on_hover_text("Duplo clique para voltar a 100%");
                    if slider_reset_on_double_click(ui, &resp, &mut scale, 1.0) {
                        config.ui_font_scale = (scale * 100.0).round() / 100.0;
                        outcome.font_scale_changed = true;
                        outcome.config_changed = true;
                    }
                    ui.label(
                        RichText::new(format!("{}%", (config.ui_font_scale * 100.0).round() as i32))
                            .monospace(),
                    );
                    if ui.button("100%").clicked() {
                        config.ui_font_scale = 1.0;
                        outcome.font_scale_changed = true;
                        outcome.config_changed = true;
                    }
                });

                if ui
                    .checkbox(&mut config.start_fullscreen, "Iniciar sempre em Tela Cheia")
                    .changed()
                {
                    outcome.config_changed = true;
                }
            });

        ui.add_space(8.0);
        ui.label(RichText::new("DECKS & MIXAGEM").strong().color(DECK_A));
        Frame::new()
            .fill(BG_INPUT)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(7.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Alcance padrão do Pitch:");
                    for &pct in &[8.0_f32, 16.0, 50.0] {
                        let sel = (config.default_pitch_range_pct - pct).abs() < 0.5;
                        if ui
                            .selectable_label(sel, format!("±{}%", pct as i32))
                            .clicked()
                        {
                            config.default_pitch_range_pct = pct;
                            outcome.apply_pitch_range_to_decks = true;
                            outcome.config_changed = true;
                        }
                    }
                });

                if ui
                    .checkbox(
                        &mut config.default_key_lock,
                        "Manter Key Lock (preservar tom original) ativado por padrão",
                    )
                    .changed()
                {
                    outcome.config_changed = true;
                }

                ui.horizontal(|ui| {
                    ui.label("Marcar ✔ TOCADA após:");
                    ui.spacing_mut().slider_width = 140.0;
                    let mut secs = config.played_threshold_secs.clamp(3.0, 60.0);
                    let resp = ui
                        .add(Slider::new(&mut secs, 3.0..=60.0).show_value(false).step_by(1.0))
                        .on_hover_text("Duplo clique para voltar ao padrão (12s)");
                    if slider_reset_on_double_click(ui, &resp, &mut secs, 12.0) {
                        config.played_threshold_secs = secs;
                        outcome.config_changed = true;
                    }
                    ui.label(
                        RichText::new(format!("{} s no ar", config.played_threshold_secs as i32))
                            .monospace(),
                    );
                });

                ui.separator();

                if ui
                    .checkbox(
                        &mut config.auto_lufs_normalize,
                        "Normalização automática de volume (Auto-LUFS)",
                    )
                    .changed()
                {
                    outcome.lufs_config_changed = true;
                    outcome.config_changed = true;
                }

                ui.horizontal(|ui| {
                    ui.label("Alvo LUFS:");
                    ui.spacing_mut().slider_width = 140.0;
                    let mut target = config.lufs_target.clamp(-18.0, -9.0);
                    let resp = ui
                        .add(
                            Slider::new(&mut target, -18.0..=-9.0)
                                .show_value(false)
                                .step_by(0.5),
                        )
                        .on_hover_text("Duplo clique para voltar ao padrão (-14.0 LUFS)");
                    if slider_reset_on_double_click(ui, &resp, &mut target, -14.0) {
                        config.lufs_target = target;
                        outcome.lufs_config_changed = true;
                        outcome.config_changed = true;
                    }
                    ui.label(
                        RichText::new(format!("{:.1} LUFS", config.lufs_target))
                            .monospace(),
                    );
                });
            });

        ui.add_space(8.0);
        ui.label(RichText::new("MODO AUTO (AUTOMIX)").strong().color(DECK_A));
        Frame::new()
            .fill(BG_INPUT)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(7.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Duração do Crossfade:");
                    ui.spacing_mut().slider_width = 110.0;
                    let mut xf = config.automix.crossfade_secs.clamp(2.0, 20.0);
                    let resp = ui
                        .add(Slider::new(&mut xf, 2.0..=20.0).show_value(false).step_by(0.5))
                        .on_hover_text("Duplo clique para voltar a 6.0s");
                    if slider_reset_on_double_click(ui, &resp, &mut xf, 6.0) {
                        config.automix.crossfade_secs = xf;
                        outcome.config_changed = true;
                    }
                    ui.label(RichText::new(format!("{xf:.1}s")).monospace());

                    ui.separator();

                    ui.label("Iniciar faltando:");
                    let mut trig = config.automix.trigger_remaining_secs.clamp(3.0, 25.0);
                    let resp2 = ui
                        .add(Slider::new(&mut trig, 3.0..=25.0).show_value(false).step_by(0.5))
                        .on_hover_text("Duplo clique para voltar a 7.0s");
                    if slider_reset_on_double_click(ui, &resp2, &mut trig, 7.0) {
                        config.automix.trigger_remaining_secs = trig;
                        outcome.config_changed = true;
                    }
                    ui.label(RichText::new(format!("{trig:.1}s")).monospace());
                });

                ui.horizontal_wrapped(|ui| {
                    if ui
                        .checkbox(&mut config.automix.sync_bpm, "Sincronizar BPM automaticamente")
                        .changed()
                    {
                        outcome.config_changed = true;
                    }
                    if ui
                        .checkbox(&mut config.automix.skip_played, "Pular músicas já tocadas")
                        .changed()
                    {
                        outcome.config_changed = true;
                    }
                    if ui
                        .checkbox(&mut config.automix.loop_playlist, "Repetir playlist ao final")
                        .changed()
                    {
                        outcome.config_changed = true;
                    }
                });
            });

        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(Button::new("Fechar").min_size(Vec2::new(90.0, 28.0)))
                .clicked()
            {
                *close_modal = true;
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_library_tab(
        &mut self,
        ui: &mut egui::Ui,
        config: &mut AppConfig,
        total_tracks_count: usize,
        ram_cache_count: usize,
        pending_analysis: usize,
        outcome: &mut SettingsOutcome,
        close_modal: &mut bool,
    ) {
        ui.label(RichText::new("DESEMPENHO & ANÁLISE").strong().color(DECK_A));
        Frame::new()
            .fill(BG_INPUT)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(7.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                if ui
                    .checkbox(
                        &mut config.auto_analyze_bpm,
                        "Analisar BPM em segundo plano automaticamente (pausa ao dar PLAY)",
                    )
                    .changed()
                {
                    outcome.config_changed = true;
                }
                ui.label(
                    RichText::new(format!(
                        "Biblioteca: {total_tracks_count} faixas • Cache RAM: {ram_cache_count} faixa(s) • Fila BPM: {pending_analysis}"
                    ))
                    .color(TEXT_MUTED),
                );
                let db_path = db_path_for(config);
                ui.label(
                    RichText::new(format!("Banco SQLite: {}", db_path.display()))
                        .small()
                        .color(TEXT_MUTED),
                );
            });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("PASTAS MONITORADAS").strong().color(DECK_A));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("+ Adicionar Pasta").clicked() {
                    outcome.add_music_folder = true;
                }
            });
        });

        Frame::new()
            .fill(BG_INPUT)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(7.0)
            .inner_margin(8.0)
            .show(ui, |ui| {
                if config.music_folders.is_empty() {
                    ui.label(
                        RichText::new("Nenhuma pasta adicionada ainda.")
                            .italics()
                            .color(TEXT_MUTED),
                    );
                } else {
                    ScrollArea::vertical()
                        .id_salt("settings_folders_scroll")
                        .max_height(130.0)
                        .show(ui, |ui| {
                            let folders = config.music_folders.clone();
                            for folder in folders {
                                ui.horizontal(|ui| {
                                    ui.add(egui::Label::new(&folder).truncate());
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                Button::new(RichText::new("✖").color(WARN_RED))
                                                    .min_size(Vec2::new(26.0, 20.0)),
                                            )
                                            .on_hover_text("Remover pasta monitorada")
                                            .clicked()
                                        {
                                            outcome.remove_music_folder = Some(folder.clone());
                                        }
                                    });
                                });
                            }
                        });
                }
            });

        ui.add_space(8.0);
        ui.label(RichText::new("MANUTENÇÃO DO CACHE").strong().color(DECK_A));
        Frame::new()
            .fill(BG_INPUT)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(7.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button("↻ Re-escanear Pastas")
                        .on_hover_text("Atualiza novas músicas e pastas")
                        .clicked()
                    {
                        outcome.rescan_folders = true;
                    }
                    if ui
                        .button("↻ Limpar faixas movidas / ausentes")
                        .on_hover_text("Remove da biblioteca arquivos que não existem mais no disco")
                        .clicked()
                    {
                        outcome.prune_missing_tracks = true;
                    }
                    if self.confirm_clear_cache {
                        if ui
                            .add(
                                Button::new(
                                    RichText::new("✔ Confirmar Limpeza Total")
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(WARN_RED),
                            )
                            .clicked()
                        {
                            outcome.clear_library_cache = true;
                            self.confirm_clear_cache = false;
                        }
                        if ui.button("Cancelar").clicked() {
                            self.confirm_clear_cache = false;
                        }
                    } else if ui
                        .add(Button::new(
                            RichText::new("✖ Limpar cache (zerar biblioteca)").color(WARN_RED),
                        ))
                        .on_hover_text(
                            "Apaga o índice em cache caso você tenha mudado suas músicas de pasta/HD",
                        )
                        .clicked()
                    {
                        self.confirm_clear_cache = true;
                    }
                });
            });

        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(Button::new("Fechar").min_size(Vec2::new(90.0, 28.0)))
                .clicked()
            {
                *close_modal = true;
            }
        });
    }
}
