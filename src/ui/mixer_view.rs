use crate::audio::AudioEngine;
use crate::audio::deck::DeckShared;
use crate::automix::AutomixState;
use crate::ui::theme::{
    AUTOMIX_PURPLE, BG_INPUT, BG_PANEL, BORDER_SUBTLE, DECK_A, DECK_B, TEXT_MUTED, TEXT_PRIMARY,
    draw_vu_meter, scaled,
};
use egui::{Align, Button, Color32, Frame, Layout, RichText, Slider, Stroke, Ui, Vec2};

fn eq_slider(
    ui: &mut Ui,
    label: &str,
    val: &mut f32,
    accent: Color32,
    font_scale: f32,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(scaled(34.0, font_scale), scaled(20.0, font_scale)),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(
                    RichText::new(label)
                        .size(scaled(12.0, font_scale))
                        .strong()
                        .color(TEXT_MUTED),
                );
            },
        );
        ui.spacing_mut().slider_width = (ui.available_width() - 38.0).clamp(52.0, 82.0);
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
        ui.label(
            RichText::new(format!("{:+.0}", *val))
                .size(scaled(12.0, font_scale))
                .monospace()
                .color(col),
        );
    });
    changed
}

fn draw_channel_strip(
    ui: &mut Ui,
    title: &str,
    shared: &DeckShared,
    accent: Color32,
    font_scale: f32,
) {
    let (mut low, mut mid, mut high) = shared.eq_gains();
    let mut vol = shared.volume();
    let (peak_l, peak_r) = shared.peaks();

    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(title)
                    .size(scaled(13.0, font_scale))
                    .strong()
                    .color(accent),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        Button::new(RichText::new("EQ 0").size(scaled(11.5, font_scale)))
                            .min_size(Vec2::new(38.0, scaled(20.0, font_scale))),
                    )
                    .on_hover_text("Resetar EQ para 0 dB")
                    .clicked()
                {
                    low = 0.0;
                    mid = 0.0;
                    high = 0.0;
                    shared.set_eq_gains(0.0, 0.0, 0.0);
                }
            });
        });

        ui.add_space(4.0);

        let mut eq_changed = false;
        eq_changed |= eq_slider(ui, "AGD", &mut high, accent, font_scale);
        eq_changed |= eq_slider(ui, "MÉD", &mut mid, accent, font_scale);
        eq_changed |= eq_slider(ui, "GRV", &mut low, accent, font_scale);
        if eq_changed {
            shared.set_eq_gains(low, mid, high);
        }

        ui.add_space(8.0);

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("VOL")
                        .size(scaled(12.0, font_scale))
                        .strong()
                        .color(TEXT_MUTED),
                );
                ui.spacing_mut().slider_width = scaled(92.0, font_scale);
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
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                draw_vu_meter(ui, peak_l, peak_r, 22.0, scaled(102.0, font_scale));
            });
        });
    });
}

pub fn draw_mixer_panel(
    ui: &mut Ui,
    audio: &AudioEngine,
    automix_state: &AutomixState,
    font_scale: f32,
    card_height: f32,
) {
    let mut master_vol = audio.mixer.master_vol();
    let mut cue_vol = audio.mixer.cue_vol();
    let mut crossfader = audio.mixer.crossfader();
    let (m_peak_l, m_peak_r) = audio.mixer.master_peaks();

    Frame::new()
        .fill(BG_PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(10.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height((card_height - 20.0).max(200.0));

            // Master & Headphone Cue top controls
            Frame::new()
                .fill(BG_INPUT)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(8.0)
                .inner_margin(Vec2::new(10.0, 6.0))
                .show(ui, |ui| {
                    let avail_w = ui.available_width();
                    let label_w = scaled(58.0, font_scale);
                    let pct_w = scaled(40.0, font_scale);
                    let slider_w = (avail_w - label_w - pct_w - 44.0).clamp(80.0, 148.0);

                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(label_w, 20.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new("MASTER")
                                                .size(scaled(12.5, font_scale))
                                                .strong()
                                                .color(TEXT_PRIMARY),
                                        );
                                    },
                                );
                                ui.spacing_mut().slider_width = slider_w;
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
                                ui.allocate_ui_with_layout(
                                    Vec2::new(pct_w, 20.0),
                                    Layout::right_to_left(Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{}%",
                                                (master_vol * 100.0).round() as i32
                                            ))
                                            .size(scaled(12.0, font_scale))
                                            .monospace()
                                            .color(TEXT_MUTED),
                                        );
                                    },
                                );
                            });

                            ui.horizontal(|ui| {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(label_w, 20.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new("FONE")
                                                .size(scaled(12.5, font_scale))
                                                .strong()
                                                .color(TEXT_MUTED),
                                        );
                                    },
                                );
                                ui.spacing_mut().slider_width = slider_w;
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
                                ui.allocate_ui_with_layout(
                                    Vec2::new(pct_w, 20.0),
                                    Layout::right_to_left(Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{}%",
                                                (cue_vol * 100.0).round() as i32
                                            ))
                                            .size(scaled(12.0, font_scale))
                                            .monospace()
                                            .color(TEXT_MUTED),
                                        );
                                    },
                                );
                            });
                        });

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            draw_vu_meter(ui, m_peak_l, m_peak_r, 20.0, scaled(44.0, font_scale));
                        });
                    });
                });

            ui.add_space(6.0);

            // Dual Channel Strips A | B
            ui.columns(2, |cols| {
                draw_channel_strip(
                    &mut cols[0],
                    "CANAL A",
                    &audio.deck_a.shared,
                    DECK_A,
                    font_scale,
                );
                draw_channel_strip(
                    &mut cols[1],
                    "CANAL B",
                    &audio.deck_b.shared,
                    DECK_B,
                    font_scale,
                );
            });

            ui.add_space(6.0);

            // Crossfader
            Frame::new()
                .fill(BG_INPUT)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(8.0)
                .inner_margin(Vec2::new(10.0, 6.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let btn_h = scaled(24.0, font_scale);
                        if ui
                            .add(
                                Button::new(
                                    RichText::new("A")
                                        .size(scaled(13.0, font_scale))
                                        .strong()
                                        .color(DECK_A),
                                )
                                .min_size(Vec2::new(28.0, btn_h)),
                            )
                            .clicked()
                        {
                            audio.mixer.set_crossfader(-1.0);
                            crossfader = -1.0;
                        }

                        let avail = (ui.available_width() - 96.0).max(90.0);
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
                            .add(
                                Button::new(RichText::new("50%").size(scaled(12.0, font_scale)))
                                    .min_size(Vec2::new(40.0, btn_h)),
                            )
                            .clicked()
                        {
                            audio.mixer.set_crossfader(0.0);
                        }

                        if ui
                            .add(
                                Button::new(
                                    RichText::new("B")
                                        .size(scaled(13.0, font_scale))
                                        .strong()
                                        .color(DECK_B),
                                )
                                .min_size(Vec2::new(28.0, btn_h)),
                            )
                            .clicked()
                        {
                            audio.mixer.set_crossfader(1.0);
                        }
                    });

                    if let AutomixState::Crossfading { progress, .. } = automix_state {
                        ui.add_space(4.0);
                        ui.add(
                            egui::ProgressBar::new(progress.clamp(0.0, 1.0))
                                .desired_height(7.0)
                                .fill(AUTOMIX_PURPLE),
                        );
                    } else {
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new("CROSSFADER")
                                    .size(scaled(11.5, font_scale))
                                    .strong()
                                    .color(TEXT_MUTED),
                            );
                        });
                    }
                });
        });
}
