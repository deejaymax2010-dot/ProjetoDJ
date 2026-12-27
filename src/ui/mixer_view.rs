use crate::audio::AudioEngine;
use crate::audio::deck::DeckShared;
use crate::automix::AutomixState;
use crate::ui::theme::{
    AUTOMIX_PURPLE, BG_INPUT, BG_PANEL, BORDER_SUBTLE, DECK_A, DECK_B, KEY_LOCK_GREEN, TEXT_MUTED,
    WARN_AMBER, WARN_RED, draw_lufs_meter_vertical, draw_vu_meter, scaled,
    slider_reset_on_double_click,
};
use egui::{Align, Button, Color32, Frame, Layout, RichText, Sense, Slider, Stroke, Ui, Vec2};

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
            Vec2::new(scaled(30.0, font_scale), scaled(18.0, font_scale)),
            Layout::left_to_right(Align::Center),
            |ui| {
                if ui
                    .add(
                        egui::Label::new(
                            RichText::new(label)
                                .size(scaled(11.5, font_scale))
                                .strong()
                                .color(TEXT_MUTED),
                        )
                        .sense(Sense::click()),
                    )
                    .on_hover_text("Duplo clique para resetar para 0 dB")
                    .double_clicked()
                {
                    *val = 0.0;
                    changed = true;
                }
            },
        );
        ui.spacing_mut().slider_width = (ui.available_width() - 36.0).clamp(40.0, 68.0);
        let resp = ui
            .add(
                Slider::new(val, -24.0..=12.0)
                    .show_value(false)
                    .step_by(0.5),
            )
            .on_hover_text("Duplo clique para resetar para 0 dB");
        if slider_reset_on_double_click(ui, &resp, val, 0.0) {
            changed = true;
        }
        let col = if val.abs() < 0.1 { TEXT_MUTED } else { accent };
        if ui
            .add(
                egui::Label::new(
                    RichText::new(format!("{:+.0}", *val))
                        .size(scaled(11.5, font_scale))
                        .monospace()
                        .color(col),
                )
                .sense(Sense::click()),
            )
            .on_hover_text("Duplo clique para resetar para 0 dB")
            .double_clicked()
        {
            *val = 0.0;
            changed = true;
        }
    });
    changed
}

fn draw_channel_strip(
    ui: &mut Ui,
    title: &str,
    shared: &DeckShared,
    peaks: (f32, f32),
    accent: Color32,
    font_scale: f32,
) {
    let (mut low, mut mid, mut high) = shared.eq_gains();
    let mut vol = shared.volume();
    let (peak_l, peak_r) = peaks;

    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(title)
                    .size(scaled(12.5, font_scale))
                    .strong()
                    .color(accent),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        Button::new(RichText::new("EQ 0").size(scaled(11.0, font_scale)))
                            .min_size(Vec2::new(36.0, scaled(18.0, font_scale))),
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
                if ui
                    .add(
                        egui::Label::new(
                            RichText::new("VOL")
                                .size(scaled(11.5, font_scale))
                                .strong()
                                .color(TEXT_MUTED),
                        )
                        .sense(Sense::click()),
                    )
                    .on_hover_text("Duplo clique para resetar volume para 100%")
                    .double_clicked()
                {
                    vol = 1.0;
                    shared.set_volume(1.0);
                }
                ui.spacing_mut().slider_width = scaled(58.0, font_scale);
                let resp = ui
                    .add(
                        Slider::new(&mut vol, 0.0..=1.2)
                            .vertical()
                            .show_value(false)
                            .step_by(0.01),
                    )
                    .on_hover_text("Volume do canal (duplo clique = 100%)");
                if slider_reset_on_double_click(ui, &resp, &mut vol, 1.0) {
                    shared.set_volume(vol);
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                draw_vu_meter(ui, peak_l, peak_r, 20.0, scaled(64.0, font_scale));
            });
        });
    });
}

#[allow(clippy::too_many_arguments)]
pub fn draw_mixer_panel(
    ui: &mut Ui,
    audio: &AudioEngine,
    automix_state: &AutomixState,
    peaks_a: (f32, f32),
    peaks_b: (f32, f32),
    master_lufs: (f32, f32),
    lufs_target: f32,
    font_scale: f32,
    card_height: f32,
) {
    let mut crossfader = audio.mixer.crossfader();
    let (lufs_m, lufs_s) = master_lufs;

    Frame::new()
        .fill(BG_PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(10.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height((card_height - 16.0).max(170.0));

            let avail_w = ui.available_width().max(260.0);
            let lufs_col_w = scaled(64.0, font_scale).min(avail_w * 0.25);
            let strip_w = ((avail_w - lufs_col_w - 16.0) * 0.5).max(95.0);
            let strip_h = scaled(166.0, font_scale);

            // Dual Channel Strips A | Center LUFS | B
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(strip_w, strip_h),
                    Layout::top_down(Align::Min),
                    |ui| {
                        draw_channel_strip(
                            ui,
                            "CANAL A",
                            &audio.deck_a.shared,
                            peaks_a,
                            DECK_A,
                            font_scale,
                        );
                    },
                );

                ui.allocate_ui_with_layout(
                    Vec2::new(lufs_col_w, strip_h),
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
                                .size(scaled(14.0, font_scale))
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
                            28.0,
                            scaled(92.0, font_scale),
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

                ui.allocate_ui_with_layout(
                    Vec2::new(strip_w, strip_h),
                    Layout::top_down(Align::Min),
                    |ui| {
                        draw_channel_strip(
                            ui,
                            "CANAL B",
                            &audio.deck_b.shared,
                            peaks_b,
                            DECK_B,
                            font_scale,
                        );
                    },
                );
            });

            ui.add_space(4.0);

            // Compact Crossfader card at bottom
            Frame::new()
                .fill(BG_INPUT)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(8.0)
                .inner_margin(Vec2::new(8.0, 5.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.spacing_mut().button_padding = Vec2::new(5.0, 2.0);
                        let btn_h = scaled(22.0, font_scale);
                        if ui
                            .add(
                                Button::new(
                                    RichText::new("A")
                                        .size(scaled(12.5, font_scale))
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

                        let avail = (ui.available_width() - 82.0).max(60.0);
                        ui.spacing_mut().slider_width = avail;
                        let resp = ui
                            .add(
                                Slider::new(&mut crossfader, -1.0..=1.0)
                                    .show_value(false)
                                    .step_by(0.01),
                            )
                            .on_hover_text("Crossfader (duplo clique = centro)");
                        if slider_reset_on_double_click(ui, &resp, &mut crossfader, 0.0) {
                            audio.mixer.set_crossfader(crossfader);
                        }

                        if ui
                            .add(
                                Button::new(RichText::new("50%").size(scaled(11.5, font_scale)))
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
                                        .size(scaled(12.5, font_scale))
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
