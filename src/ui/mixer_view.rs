use crate::audio::AudioEngine;
use crate::audio::deck::DeckShared;
use crate::automix::AutomixState;
use crate::ui::theme::{
    AUTOMIX_PURPLE, BG_ELEVATED, BG_PANEL, BORDER_SUBTLE, DECK_A, DECK_B, TEXT_MUTED,
    TEXT_PRIMARY, draw_vu_meter,
};
use egui::{Align, Button, Color32, Frame, Layout, RichText, Slider, Stroke, Ui, Vec2};

fn eq_slider(ui: &mut Ui, label: &str, val: &mut f32, accent: Color32) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(Vec2::new(28.0, 18.0), Layout::left_to_right(Align::Center), |ui| {
            ui.label(RichText::new(label).small().color(TEXT_MUTED));
        });
        ui.spacing_mut().slider_width = 72.0;
        let resp = ui.add(
            Slider::new(val, -24.0..=12.0)
                .show_value(false)
                .step_by(0.5),
        );
        if resp.double_clicked() {
            *val = 0.0;
            changed = true;
        } else if resp.changed() {
            changed = true;
        }
        let col = if val.abs() < 0.1 { TEXT_MUTED } else { accent };
        ui.label(RichText::new(format!("{:+.0}", *val)).small().monospace().color(col));
    });
    changed
}

fn draw_channel_strip(ui: &mut Ui, title: &str, shared: &DeckShared, accent: Color32) {
    let (mut low, mut mid, mut high) = shared.eq_gains();
    let mut vol = shared.volume();
    let (peak_l, peak_r) = shared.peaks();

    ui.vertical_centered(|ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).small().strong().color(accent));
            if ui
                .add(Button::new(RichText::new("EQ 0").small()).min_size(Vec2::new(34.0, 16.0)))
                .on_hover_text("Resetar EQ para 0 dB")
                .clicked()
            {
                low = 0.0;
                mid = 0.0;
                high = 0.0;
                shared.set_eq_gains(0.0, 0.0, 0.0);
            }
        });

        let mut eq_changed = false;
        eq_changed |= eq_slider(ui, "AGD", &mut high, accent);
        eq_changed |= eq_slider(ui, "MÉD", &mut mid, accent);
        eq_changed |= eq_slider(ui, "GRV", &mut low, accent);
        if eq_changed {
            shared.set_eq_gains(low, mid, high);
        }

        ui.add_space(4.0);

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("VOL").small().color(TEXT_MUTED));
                ui.spacing_mut().slider_width = 86.0;
                let resp = ui.add(
                    Slider::new(&mut vol, 0.0..=1.2)
                        .vertical()
                        .show_value(false)
                        .step_by(0.01),
                );
                if resp.double_clicked() {
                    vol = 1.0;
                    shared.set_volume(1.0);
                } else if resp.changed() {
                    shared.set_volume(vol);
                }
            });
            draw_vu_meter(ui, peak_l, peak_r, 18.0, 96.0);
        });
    });
}

pub fn draw_mixer_panel(ui: &mut Ui, audio: &AudioEngine, automix_state: &AutomixState) {
    let mut master_vol = audio.mixer.master_vol();
    let mut cue_vol = audio.mixer.cue_vol();
    let mut crossfader = audio.mixer.crossfader();
    let (m_peak_l, m_peak_r) = audio.mixer.master_peaks();

    Frame::new()
        .fill(BG_PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.set_min_width(300.0);

            // Master & Headphone Cue top controls
            Frame::new()
                .fill(BG_ELEVATED)
                .corner_radius(4.0)
                .inner_margin(Vec2::new(8.0, 5.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("MASTER").small().strong().color(TEXT_PRIMARY));
                                ui.spacing_mut().slider_width = 115.0;
                                if ui
                                    .add(
                                        Slider::new(&mut master_vol, 0.0..=1.25)
                                            .show_value(false)
                                            .step_by(0.01),
                                    )
                                    .changed()
                                {
                                    audio.mixer.set_master_vol(master_vol);
                                }
                                ui.label(
                                    RichText::new(format!("{}%", (master_vol * 100.0).round() as i32))
                                        .small()
                                        .monospace()
                                        .color(TEXT_MUTED),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("FONE   ").small().strong().color(TEXT_MUTED));
                                ui.spacing_mut().slider_width = 115.0;
                                if ui
                                    .add(
                                        Slider::new(&mut cue_vol, 0.0..=1.25)
                                            .show_value(false)
                                            .step_by(0.01),
                                    )
                                    .changed()
                                {
                                    audio.mixer.set_cue_vol(cue_vol);
                                }
                                ui.label(
                                    RichText::new(format!("{}%", (cue_vol * 100.0).round() as i32))
                                        .small()
                                        .monospace()
                                        .color(TEXT_MUTED),
                                );
                            });
                        });

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            draw_vu_meter(ui, m_peak_l, m_peak_r, 18.0, 38.0);
                        });
                    });
                });

            ui.add_space(6.0);

            // Dual Channel Strips A | B
            ui.columns(2, |cols| {
                draw_channel_strip(&mut cols[0], "CANAL A", &audio.deck_a.shared, DECK_A);
                draw_channel_strip(&mut cols[1], "CANAL B", &audio.deck_b.shared, DECK_B);
            });

            ui.add_space(6.0);

            // Crossfader
            Frame::new()
                .fill(BG_ELEVATED)
                .corner_radius(4.0)
                .inner_margin(Vec2::new(8.0, 5.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                Button::new(RichText::new("A").small().strong().color(DECK_A))
                                    .min_size(Vec2::new(26.0, 20.0)),
                            )
                            .clicked()
                        {
                            audio.mixer.set_crossfader(-1.0);
                            crossfader = -1.0;
                        }

                        let avail = (ui.available_width() - 78.0).max(100.0);
                        ui.spacing_mut().slider_width = avail;
                        let resp = ui.add(
                            Slider::new(&mut crossfader, -1.0..=1.0)
                                .show_value(false)
                                .step_by(0.01),
                        );
                        if resp.double_clicked() {
                            crossfader = 0.0;
                            audio.mixer.set_crossfader(0.0);
                        } else if resp.changed() {
                            audio.mixer.set_crossfader(crossfader);
                        }

                        if ui
                            .add(Button::new(RichText::new("50%").small()).min_size(Vec2::new(34.0, 20.0)))
                            .clicked()
                        {
                            audio.mixer.set_crossfader(0.0);
                        }

                        if ui
                            .add(
                                Button::new(RichText::new("B").small().strong().color(DECK_B))
                                    .min_size(Vec2::new(26.0, 20.0)),
                            )
                            .clicked()
                        {
                            audio.mixer.set_crossfader(1.0);
                        }
                    });

                    if let AutomixState::Crossfading { progress, .. } = automix_state {
                        ui.add_space(3.0);
                        ui.add(
                            egui::ProgressBar::new(progress.clamp(0.0, 1.0))
                                .desired_height(6.0)
                                .fill(AUTOMIX_PURPLE),
                        );
                    } else {
                        ui.centered_and_justified(|ui| {
                            ui.label(RichText::new("CROSSFADER").small().color(Color32::from_rgb(120, 130, 145)));
                        });
                    }
                });
        });
}
