use crate::audio::AudioEngine;
use crate::audio::deck::DeckShared;
use crate::automix::AutomixState;
use crate::ui::theme::{
    AUTOMIX_PURPLE, BG_INPUT, BG_PANEL, BORDER_SUBTLE, DECK_A, DECK_B, KEY_LOCK_GREEN, TEXT_MUTED,
    WARN_AMBER, WARN_RED, draw_lufs_meter_vertical, draw_vu_meter, scaled,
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
            Vec2::new(scaled(28.0, font_scale), scaled(18.0, font_scale)),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(
                    RichText::new(label)
                        .size(scaled(11.0, font_scale))
                        .strong()
                        .color(TEXT_MUTED),
                );
            },
        );
        ui.spacing_mut().slider_width = (ui.available_width() - 32.0).clamp(38.0, 64.0);
        let resp = ui
            .add(
                Slider::new(val, -24.0..=12.0)
                    .show_value(false)
                    .step_by(0.5),
            )
            .on_hover_text("Duplo clique = 0 dB");
        if resp.double_clicked() {
            *val = 0.0;
            changed = true;
        } else if resp.changed() {
            changed = true;
        }
        let col = if val.abs() < 0.1 { TEXT_MUTED } else { accent };
        ui.label(
            RichText::new(format!("{:+.0}", *val))
                .size(scaled(11.0, font_scale))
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
                    .size(scaled(12.0, font_scale))
                    .strong()
                    .color(accent),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        Button::new(RichText::new("0 dB").size(scaled(10.5, font_scale)))
                            .min_size(Vec2::new(34.0, scaled(18.0, font_scale))),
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

        ui.add_space(2.0);

        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            let mut eq_changed = false;
            eq_changed |= eq_slider(ui, "AGD", &mut high, accent, font_scale);
            eq_changed |= eq_slider(ui, "MÉD", &mut mid, accent, font_scale);
            eq_changed |= eq_slider(ui, "GRV", &mut low, accent, font_scale);
            if eq_changed {
                shared.set_eq_gains(low, mid, high);
            }
        });

        ui.add_space(4.0);

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("VOL")
                        .size(scaled(11.0, font_scale))
                        .strong()
                        .color(TEXT_MUTED),
                );
                ui.spacing_mut().slider_width = scaled(56.0, font_scale);
                let resp = ui
                    .add(
                        Slider::new(&mut vol, 0.0..=1.2)
                            .vertical()
                            .show_value(false)
                            .step_by(0.01),
                    )
                    .on_hover_text("Volume do canal (duplo clique = 100%)");
                if resp.double_clicked() {
                    vol = 1.0;
                    shared.set_volume(1.0);
                } else if resp.changed() {
                    shared.set_volume(vol);
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                draw_vu_meter(ui, peak_l, peak_r, 18.0, scaled(62.0, font_scale));
            });
        });
    });
}

pub fn draw_mixer_panel(
    ui: &mut Ui,
    audio: &AudioEngine,
    automix_state: &AutomixState,
    lufs_target: f32,
    font_scale: f32,
    card_height: f32,
) {
    let mut crossfader = audio.mixer.crossfader();
    let (lufs_m, lufs_s) = audio.mixer.master_lufs();

    Frame::new()
        .fill(BG_PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(10.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height((card_height - 16.0).max(178.0));

            let avail_w = ui.available_width().max(260.0);
            let lufs_col_w = scaled(68.0, font_scale).min(avail_w * 0.28);
            let strip_w = ((avail_w - lufs_col_w - 16.0) * 0.5).max(95.0);

            ui.horizontal_top(|ui| {
                // Canal A (EQ 3-band + VOL + VU)
                ui.allocate_ui_with_layout(
                    Vec2::new(strip_w, scaled(162.0, font_scale)),
                    Layout::top_down(Align::Min),
                    |ui| {
                        draw_channel_strip(ui, "CANAL A", &audio.deck_a.shared, DECK_A, font_scale);
                    },
                );

                // Center Stage Console Pro LUFS Loudness Meter
                ui.allocate_ui_with_layout(
                    Vec2::new(lufs_col_w, scaled(162.0, font_scale)),
                    Layout::top_down(Align::Center),
                    |ui| {
                        let lufs_col = if lufs_m <= -55.0 {
                            TEXT_MUTED
                        } else if lufs_m >= -7.0 {
                            WARN_RED
                        } else if lufs_m >= -11.0 {
                            WARN_AMBER
                        } else {
                            KEY_LOCK_GREEN
                        };
                        let readout = if lufs_m <= -55.0 {
                            "—.-".to_string()
                        } else {
                            format!("{lufs_m:.1}")
                        };
                        ui.label(
                            RichText::new(readout)
                                .size(scaled(14.5, font_scale))
                                .strong()
                                .monospace()
                                .color(lufs_col),
                        );
                        ui.label(
                            RichText::new("LUFS")
                                .size(scaled(9.5, font_scale))
                                .strong()
                                .color(TEXT_MUTED),
                        );
                        draw_lufs_meter_vertical(
                            ui,
                            lufs_m,
                            lufs_s,
                            lufs_target,
                            30.0,
                            scaled(102.0, font_scale),
                        );
                        let short_txt = if lufs_s <= -55.0 {
                            format!("Alvo {lufs_target:.0}")
                        } else {
                            format!("3s {lufs_s:.1}")
                        };
                        ui.label(
                            RichText::new(short_txt)
                                .size(scaled(9.5, font_scale))
                                .monospace()
                                .color(TEXT_MUTED),
                        );
                    },
                );

                // Canal B (EQ 3-band + VOL + VU)
                ui.allocate_ui_with_layout(
                    Vec2::new(strip_w, scaled(162.0, font_scale)),
                    Layout::top_down(Align::Min),
                    |ui| {
                        draw_channel_strip(ui, "CANAL B", &audio.deck_b.shared, DECK_B, font_scale);
                    },
                );
            });

            ui.add_space(4.0);

            // Compact Crossfader / Balance strip at bottom
            Frame::new()
                .fill(BG_INPUT)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(8.0)
                .inner_margin(Vec2::new(8.0, 5.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let btn_h = scaled(22.0, font_scale);
                        if ui
                            .add(
                                Button::new(
                                    RichText::new("A")
                                        .size(scaled(12.0, font_scale))
                                        .strong()
                                        .color(DECK_A),
                                )
                                .min_size(Vec2::new(26.0, btn_h)),
                            )
                            .clicked()
                        {
                            audio.mixer.set_crossfader(-1.0);
                            crossfader = -1.0;
                        }

                        let avail = (ui.available_width() - 92.0).max(80.0);
                        ui.spacing_mut().slider_width = avail;
                        let resp = ui
                            .add(
                                Slider::new(&mut crossfader, -1.0..=1.0)
                                    .show_value(false)
                                    .step_by(0.01),
                            )
                            .on_hover_text("Crossfader (duplo clique = centro)");
                        if resp.double_clicked() {
                            crossfader = 0.0;
                            audio.mixer.set_crossfader(0.0);
                        } else if resp.changed() {
                            audio.mixer.set_crossfader(crossfader);
                        }

                        if ui
                            .add(
                                Button::new(RichText::new("50%").size(scaled(11.0, font_scale)))
                                    .min_size(Vec2::new(38.0, btn_h)),
                            )
                            .on_hover_text("Centralizar Crossfader")
                            .clicked()
                        {
                            audio.mixer.set_crossfader(0.0);
                        }

                        if ui
                            .add(
                                Button::new(
                                    RichText::new("B")
                                        .size(scaled(12.0, font_scale))
                                        .strong()
                                        .color(DECK_B),
                                )
                                .min_size(Vec2::new(26.0, btn_h)),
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
                    }
                });
        });
}
