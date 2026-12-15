use crate::audio::AudioEngine;
use crate::audio::devices::{asio_compiled_in, default_internal_audio_config};
use crate::config::{AudioConfig, ChannelRouting};
use crate::ui::theme::{
    BG_INPUT, DARK_TEXT_ON_ACCENT, DECK_A, KEY_LOCK_GREEN, TEXT_MUTED, TEXT_PRIMARY, WARN_RED,
};
use egui::{Align, Button, Frame, Layout, RichText, Stroke, Vec2};
use std::collections::BTreeSet;

pub struct AudioSettingsModal {
    pub open: bool,
    pub draft: AudioConfig,
}

impl AudioSettingsModal {
    pub fn new(current: &AudioConfig) -> Self {
        Self {
            open: false,
            draft: current.clone(),
        }
    }

    pub fn open_with(&mut self, current: &AudioConfig) {
        self.draft = current.clone();
        self.open = true;
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        audio: &mut AudioEngine,
    ) -> Option<AudioConfig> {
        if !self.open {
            return None;
        }
        let mut applied: Option<AudioConfig> = None;
        let mut keep_open = self.open;
        let mut close_modal = false;

        egui::Window::new("Configurações de Áudio & Driver ASIO")
            .open(&mut keep_open)
            .resizable(false)
            .collapsible(false)
            .default_width(550.0)
            .show(ctx, |ui| {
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
                        format!("Drivers ASIO: {asio_count}")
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

                let selected_host = self
                    .draft
                    .preferred_host
                    .clone()
                    .filter(|h| hosts.contains(h))
                    .or_else(|| hosts.first().cloned())
                    .unwrap_or_else(|| "Padrão".to_string());
                if self.draft.preferred_host.as_deref() != Some(selected_host.as_str())
                    && !hosts.is_empty()
                {
                    self.draft.preferred_host = Some(selected_host.clone());
                }

                // Host selector
                ui.horizontal(|ui| {
                    ui.label("Driver / API:");
                    egui::ComboBox::from_id_salt("audio_host_combo")
                        .selected_text(if selected_host.eq_ignore_ascii_case("ASIO") {
                            "ASIO (Baixa Latência)".to_string()
                        } else {
                            selected_host.clone()
                        })
                        .width(280.0)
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
                                    self.draft.device_id = audio
                                        .cached_devices
                                        .iter()
                                        .find(|d| d.host_name == *h)
                                        .map(|d| d.device_id.clone());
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

                if let Some(dev) = current_dev
                    && self.draft.device_id.as_deref() != Some(dev.device_id.as_str())
                {
                    self.draft.device_id = Some(dev.device_id.clone());
                }

                ui.horizontal(|ui| {
                    ui.label("Dispositivo:  ");
                    let dev_label = current_dev
                        .map(|d| format!("{} ({} ch)", d.display_name, d.max_output_channels))
                        .unwrap_or_else(|| "Nenhum dispositivo encontrado".to_string());
                    egui::ComboBox::from_id_salt("audio_device_combo")
                        .selected_text(dev_label)
                        .width(280.0)
                        .show_ui(ui, |ui| {
                            for d in &host_devices {
                                let label = format!(
                                    "{} ({} ch • {} Hz)",
                                    d.display_name, d.max_output_channels, d.default_sample_rate
                                );
                                if ui
                                    .selectable_label(
                                        self.draft.device_id.as_deref()
                                            == Some(d.device_id.as_str()),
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
                                ui.selectable_value(
                                    &mut self.draft.sample_rate,
                                    sr,
                                    format!("{sr} Hz"),
                                );
                            }
                        });

                    ui.label("Buffer:");
                    egui::ComboBox::from_id_salt("audio_buf_combo")
                        .selected_text(format!("{} smp", self.draft.buffer_size))
                        .width(105.0)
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
                        .width(280.0)
                        .show_ui(ui, |ui| {
                            let stereo = ChannelRouting::StereoMaster { left: 0, right: 1 };
                            ui.selectable_value(
                                &mut self.draft.routing,
                                stereo.clone(),
                                stereo.label_pt(),
                            );
                            if max_ch >= 2 {
                                let split = ChannelRouting::SplitMono {
                                    master_ch: 0,
                                    cue_ch: 1,
                                };
                                ui.selectable_value(
                                    &mut self.draft.routing,
                                    split.clone(),
                                    split.label_pt(),
                                );
                            }
                            if max_ch >= 4 {
                                let multi = ChannelRouting::MultiChannel {
                                    master_pair: (0, 1),
                                    cue_pair: (2, 3),
                                };
                                ui.selectable_value(
                                    &mut self.draft.routing,
                                    multi.clone(),
                                    multi.label_pt(),
                                );
                            }
                        });
                });

                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "Dica: no Windows, use o driver ASIO nativo da sua interface ou ASIO4ALL \
                         para menor latência. Com interfaces de 4+ saídas, selecione Multicanal ASIO \
                         para ter Master (1/2) e Fone (3/4) separados.",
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
                        applied = Some(self.draft.clone());
                        close_modal = true;
                    }
                    if ui
                        .add(Button::new("Cancelar").min_size(Vec2::new(90.0, 30.0)))
                        .clicked()
                    {
                        close_modal = true;
                    }
                });
            });

        if close_modal {
            keep_open = false;
        }
        self.open = keep_open;
        applied
    }
}
