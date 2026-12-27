//! Interface da aba principal `MINI MIX FLOW 8` (Channel Strips + Rack FX individual com curva EQ)
//! e do painel lateral direito `EFEITOS` (Deck A | Deck B | Mic FLOW 8).

use crate::audio::AudioEngine;
use crate::audio::deck::DeckId;
use crate::audio::fx::{
    DelaySyncDiv, MAX_AFB_NOTCHES, ReverbType, TelephoneMode, compute_afb_notch_db,
    compute_eq_curve_db,
};
use crate::audio::minimix::{
    ChannelPreset, ChannelRouteMode, DeckFxShared, MINIMIX_STRIPS, MiniMixChannelConfig,
    MiniMixConfig, MiniMixScene,
};
use crate::config::AudioConfig;
use crate::ui::theme::{
    AUTOMIX_PURPLE, BG_ELEVATED, BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE,
    DARK_TEXT_ON_ACCENT, DECK_A, DECK_B_TEXT, KEY_LOCK_GREEN, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, WARN_AMBER, WARN_RED, WARN_RED_BTN, draw_pill, draw_vu_meter, scaled,
    slider_reset_on_double_click,
};
use egui::{
    Align, Button, Color32, Frame, Layout, Pos2, Rect, RichText, ScrollArea, Sense, Slider, Stroke,
    StrokeKind, TextEdit, Ui, Vec2,
};
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideEffectsTarget {
    DeckA,
    DeckB,
    MicFlow8,
}

pub struct MiniMixUiState {
    pub selected_channel: usize,
    pub show_flow8_guide: bool,
    pub new_scene_name: String,
    pub side_target: SideEffectsTarget,
    pub side_mic_channel: usize,
    pub last_afb_rev: u64,
    pub afb_pending_cmd_until: [Option<std::time::Instant>; MINIMIX_STRIPS],
}

impl Default for MiniMixUiState {
    fn default() -> Self {
        Self {
            selected_channel: 0,
            show_flow8_guide: false,
            new_scene_name: String::new(),
            side_target: SideEffectsTarget::DeckA,
            side_mic_channel: 0,
            last_afb_rev: 0,
            afb_pending_cmd_until: [None; MINIMIX_STRIPS],
        }
    }
}

pub enum MiniMixUiAction {
    SaveConfig,
    ChannelChanged(usize),
    SetAfbNotches(usize),
    ClearAfbNotches(usize),
    SyncAll,
    PanicFx,
    EnableFlow8Auto,
    OpenAudioSettings,
    SwitchToMiniMixTab,
}

fn db_slider_label(db: f32) -> String {
    if db <= -59.5 {
        "-∞".to_string()
    } else {
        format!("{db:+.1}")
    }
}

fn draw_eq_curve_graph(ui: &mut Ui, ch: &MiniMixChannelConfig, sr: f64, height: f32) {
    let width = ui.available_width().max(220.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let p = ui.painter_at(rect);

    p.rect_filled(rect, 7.0, BG_INPUT);
    p.rect_stroke(
        rect,
        7.0,
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        StrokeKind::Inside,
    );

    let inner = rect.shrink2(Vec2::new(28.0, 14.0));
    let db_to_y = |db: f32| -> f32 {
        let norm = (1.0 - (db.clamp(-24.0, 24.0) + 24.0) / 48.0).clamp(0.0, 1.0);
        inner.min.y + norm * inner.height()
    };

    // Grade horizontal (+12, 0, -12 dB)
    for db in [-12.0f32, 0.0, 12.0] {
        let y = db_to_y(db);
        let col = if db.abs() < 0.1 {
            BORDER_STRONG
        } else {
            Color32::from_rgb(30, 34, 42)
        };
        p.line_segment([Pos2::new(inner.min.x, y), Pos2::new(inner.max.x, y)], Stroke::new(1.0_f32, col));
        p.text(
            Pos2::new(rect.min.x + 4.0, y),
            egui::Align2::LEFT_CENTER,
            format!("{db:+.0}"),
            egui::FontId::monospace(9.0),
            TEXT_MUTED,
        );
    }

    // Grade vertical logarítmica (50, 100, 360, 1k, 3k, 10k)
    let log_min = 20.0_f64.ln();
    let log_max = 20_000.0_f64.ln();
    let freq_to_x = |f: f64| -> f32 {
        let t = ((f.ln() - log_min) / (log_max - log_min)).clamp(0.0, 1.0) as f32;
        inner.min.x + t * inner.width()
    };
    for &(f, lbl) in &[
        (100.0, "100"),
        (360.0, "360"),
        (1000.0, "1k"),
        (3000.0, "3k"),
        (10_000.0, "10k"),
    ] {
        let x = freq_to_x(f);
        p.line_segment(
            [Pos2::new(x, inner.min.y), Pos2::new(x, inner.max.y)],
            Stroke::new(1.0_f32, Color32::from_rgb(28, 31, 38)),
        );
        p.text(
            Pos2::new(x, rect.max.y - 2.0),
            egui::Align2::CENTER_BOTTOM,
            lbl,
            egui::FontId::monospace(8.5),
            TEXT_MUTED,
        );
    }

    // Curva combinada HPF + EQ 4 bandas + Voz de Telefone (+ sobreposição dos cortes Anti-Microfonia)
    let log_span = log_max - log_min;
    let base_steps = 160usize;
    let mut freqs = Vec::with_capacity(base_steps + ch.afb_notches.len() * 5);
    for i in 0..base_steps {
        let t = i as f64 / (base_steps - 1) as f64;
        freqs.push((log_min + t * log_span).exp());
    }
    if ch.afb_eq_enabled {
        for n in &ch.afb_notches {
            let f = n.freq_hz.clamp(25.0, 19_000.0) as f64;
            freqs.push((f * 0.97).max(20.0));
            freqs.push((f * 0.99).max(20.0));
            freqs.push(f);
            freqs.push((f * 1.01).min(20_000.0));
            freqs.push((f * 1.03).min(20_000.0));
        }
        freqs.sort_by(|a, b| a.total_cmp(b));
    }

    let curve_col = if ch.phone_enabled { WARN_AMBER } else { DECK_A };
    let mut pts = Vec::with_capacity(freqs.len());
    let mut pts_afb = Vec::with_capacity(freqs.len());
    let show_afb = ch.afb_eq_enabled && !ch.afb_notches.is_empty();
    for &freq in &freqs {
        let base_db = compute_eq_curve_db(
            freq,
            sr,
            ch.hpf_enabled,
            ch.hpf_hz,
            ch.eq_low_db,
            ch.eq_low_mid_db,
            ch.eq_high_mid_db,
            ch.eq_high_db,
            ch.phone_enabled,
            ch.phone_mode(),
        );
        let x = freq_to_x(freq);
        pts.push(Pos2::new(x, db_to_y(base_db)));
        if show_afb {
            let afb_db = compute_afb_notch_db(freq, sr, &ch.afb_notches);
            pts_afb.push(Pos2::new(x, db_to_y((base_db + afb_db).clamp(-24.0, 24.0))));
        }
    }
    let zero_y = db_to_y(0.0);
    let fill_col = Color32::from_rgba_unmultiplied(curve_col.r(), curve_col.g(), curve_col.b(), 34);
    for w in pts.windows(2) {
        p.rect_filled(
            Rect::from_min_max(
                Pos2::new(w[0].x, w[0].y.min(zero_y)),
                Pos2::new(w[1].x.max(w[0].x + 0.5), w[0].y.max(zero_y)),
            ),
            0.0,
            fill_col,
        );
    }
    if show_afb {
        p.add(egui::Shape::line(pts_afb, Stroke::new(1.8_f32, KEY_LOCK_GREEN)));
        for n in &ch.afb_notches {
            let nx = freq_to_x(n.freq_hz as f64);
            p.line_segment(
                [Pos2::new(nx, inner.min.y), Pos2::new(nx, inner.max.y)],
                Stroke::new(
                    0.8_f32,
                    Color32::from_rgba_unmultiplied(
                        KEY_LOCK_GREEN.r(),
                        KEY_LOCK_GREEN.g(),
                        KEY_LOCK_GREEN.b(),
                        80,
                    ),
                ),
            );
        }
    }
    p.add(egui::Shape::line(pts, Stroke::new(2.0_f32, curve_col)));

    // Marcador de faixa telefônica
    if ch.phone_enabled {
        let (hp, lp, _, _) = ch.phone_mode().params();
        p.text(
            Pos2::new(inner.max.x - 4.0, inner.min.y - 2.0),
            egui::Align2::RIGHT_TOP,
            format!("{} • {:.0}Hz–{:.1}kHz", ch.phone_mode().label_pt(), hp, lp / 1000.0),
            egui::FontId::monospace(9.5),
            WARN_AMBER,
        );
    }
}

/// Aba completa `MINI MIX FLOW 8`.
#[allow(clippy::too_many_arguments)]
pub fn draw_minimix_tab(
    ui: &mut Ui,
    audio: &AudioEngine,
    audio_cfg: &AudioConfig,
    cfg: &mut MiniMixConfig,
    ui_state: &mut MiniMixUiState,
    font_scale: f32,
) -> Vec<MiniMixUiAction> {
    let mut actions = Vec::new();
    let sel = ui_state.selected_channel.min(MINIMIX_STRIPS - 1);
    ui_state.selected_channel = sel;
    let grouped = cfg.flow8_grouped_layout;

    // Barra de status superior do Mini Mix
    Frame::new()
        .fill(BG_PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(9.0)
        .inner_margin(Vec2::new(10.0, 7.0))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let st = &audio.status;
                if st.input_active {
                    let mode_txt = if st.duplex_shared_asio {
                        format!("● ASIO FULL-DUPLEX • {} IN / {} OUT • {} Hz", st.input_channels, st.channels, st.sample_rate)
                    } else {
                        format!("● ENTRADA ATIVA • {} ({} IN)", st.input_device_name.as_deref().unwrap_or("—"), st.input_channels)
                    };
                    draw_pill(
                        ui,
                        &mode_txt,
                        DARK_TEXT_ON_ACCENT,
                        KEY_LOCK_GREEN,
                        None,
                        scaled(11.0, font_scale),
                    );
                } else {
                    draw_pill(
                        ui,
                        "ENTRADA AO VIVO DESLIGADA",
                        WARN_AMBER,
                        Color32::from_rgba_unmultiplied(255, 195, 48, 30),
                        Some(WARN_AMBER),
                        scaled(11.0, font_scale),
                    );
                    if ui
                        .add(
                            Button::new(
                                RichText::new(if audio_cfg.enable_live_input {
                                    "⚙ Configurar FLOW 8"
                                } else {
                                    "⚡ Ativar FLOW 8 / Entrada Ao Vivo"
                                })
                                .size(scaled(11.5, font_scale))
                                .strong()
                                .color(DARK_TEXT_ON_ACCENT),
                            )
                            .fill(KEY_LOCK_GREEN),
                        )
                        .clicked()
                    {
                        actions.push(MiniMixUiAction::EnableFlow8Auto);
                    }
                }

                // Escudo Anti-Loopback IN 9/10
                let p910 = audio.minimix.shared.in_9_10_peak();
                let lock_tip = if p910 > 0.05 {
                    "Proteção anti-loopback ativa: retorno USB IN 9/10 bloqueado (sinal detectado)"
                } else {
                    "Proteção anti-loopback ativa: retorno USB IN 9/10 sempre bloqueado"
                };
                draw_pill(
                    ui,
                    "🔒 IN 9/10 BLOQUEADO",
                    WARN_RED,
                    Color32::from_rgba_unmultiplied(235, 77, 75, 28),
                    Some(WARN_RED),
                    scaled(10.5, font_scale),
                )
                .on_hover_text(lock_tip);

                // Toggle layout FLOW 8 (4 Mono + 2 Stereo vs 8 Mono)
                let lay_lbl = if grouped {
                    "Layout: FLOW 8 (4M+2ST)"
                } else {
                    "Layout: 8 Canais"
                };
                if ui
                    .add(Button::new(
                        RichText::new(lay_lbl).size(scaled(11.0, font_scale)),
                    ))
                    .clicked()
                {
                    cfg.flow8_grouped_layout = !cfg.flow8_grouped_layout;
                    if cfg.flow8_grouped_layout {
                        if ui_state.selected_channel == 5 {
                            ui_state.selected_channel = 4;
                        } else if ui_state.selected_channel == 7 {
                            ui_state.selected_channel = 6;
                        }
                    }
                    audio
                        .minimix
                        .grouped_layout
                        .store(cfg.flow8_grouped_layout, Ordering::Relaxed);
                    actions.push(MiniMixUiAction::SaveConfig);
                }

                // Cenas do Show
                egui::ComboBox::from_id_salt("minimix_scene_combo")
                    .selected_text("Cenas do Show")
                    .width(126.0)
                    .show_ui(ui, |ui| {
                        let scene_count = cfg.scenes.len();
                        for si in 0..scene_count {
                            let sname = cfg.scenes[si].name.clone();
                            if ui.button(&sname).clicked() {
                                // Preserva o EQ corretivo Anti-Microfonia da sala ao trocar de cena
                                let saved_afb: Vec<_> = cfg
                                    .channels
                                    .iter()
                                    .map(|c| (c.afb_eq_enabled, c.afb_notches.clone(), c.afb_sensitivity))
                                    .collect();
                                cfg.channels = cfg.scenes[si].channels.clone();
                                cfg.ensure_valid();
                                for (ci, (en, notches, sens)) in saved_afb.into_iter().enumerate() {
                                    if let Some(ch) = cfg.channels.get_mut(ci) {
                                        ch.afb_eq_enabled = en;
                                        ch.afb_notches = notches;
                                        ch.afb_sensitivity = sens;
                                        ch.afb_learn_enabled = false;
                                    }
                                }
                                actions.push(MiniMixUiAction::SyncAll);
                                actions.push(MiniMixUiAction::SaveConfig);
                            }
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut ui_state.new_scene_name)
                                    .hint_text("Nova cena...")
                                    .desired_width(90.0),
                            );
                            if ui.button("+").clicked() && !ui_state.new_scene_name.trim().is_empty()
                            {
                                cfg.scenes.push(MiniMixScene {
                                    name: ui_state.new_scene_name.trim().to_string(),
                                    channels: cfg.channels.clone(),
                                });
                                ui_state.new_scene_name.clear();
                                actions.push(MiniMixUiAction::SaveConfig);
                            }
                        });
                    });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            Button::new(
                                RichText::new("PANIC FX")
                                    .size(scaled(11.5, font_scale))
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(WARN_RED_BTN)
                            .min_size(Vec2::new(82.0, scaled(25.0, font_scale))),
                        )
                        .on_hover_text("Corta instantaneamente reverb/delay travados (atalho: F12)")
                        .clicked()
                    {
                        actions.push(MiniMixUiAction::PanicFx);
                    }
                    if ui
                        .button(
                            RichText::new("? Guia FLOW 8")
                                .size(scaled(11.0, font_scale))
                                .color(DECK_A),
                        )
                        .clicked()
                    {
                        ui_state.show_flow8_guide = !ui_state.show_flow8_guide;
                    }
                    if ui
                        .button(RichText::new("⚙ Áudio").size(scaled(11.0, font_scale)))
                        .clicked()
                    {
                        actions.push(MiniMixUiAction::OpenAudioSettings);
                    }
                });
            });

            if ui_state.show_flow8_guide {
                ui.add_space(5.0);
                Frame::new()
                    .fill(BG_INPUT)
                    .stroke(Stroke::new(1.0_f32, DECK_A))
                    .corner_radius(6.0)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "PASSO A PASSO BEHRINGER FLOW 8:   \
                                 1) Na mesa: MENU → USB-MODE → RECORDING (24-bit / 48 kHz, 10 IN × 4 OUT).   \
                                 2) No RustDJ → ⚙ Áudio: clique em 'Atualizar Drivers', selecione FLOW 8 ASIO, buffer 128 smp, Master 1/2 + Fone 3/4 e ative Entrada Ao Vivo.   \
                                 3) Modo INSERT (Voz Telefone / EQ / Comp / Ducking): deixe o fader físico do canal zerado (-∞) na mesa e regule só o GAIN — o som sai pronto pelo USB OUT 1/2 sem voz dobrada!   \
                                 4) Modo WET (cantores com retorno direto): deixe o fader aberto na mesa; o RustDJ envia só a cauda de Reverb/Delay.",
                            )
                            .size(scaled(11.0, font_scale))
                            .color(TEXT_SECONDARY),
                        );
                    });
            }
        });

    ui.add_space(6.0);

    // Área principal dividida: Esquerda (Mixer Strips) | Direita (Rack FX Individual)
    let total_w = ui.available_width().max(700.0);
    let total_h = ui.available_height().max(340.0);
    let rack_w = (total_w * 0.37).clamp(320.0, 470.0);
    let strips_w = (total_w - rack_w - 8.0).max(360.0);

    ui.horizontal_top(|ui| {
        // ESQUERDA: Channel Strips da FLOW 8 + Retornos DJ Decks & Sampler
        ui.allocate_ui_with_layout(
            Vec2::new(strips_w, total_h),
            Layout::top_down(Align::Min),
            |ui| {
                Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(10.0)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height((total_h - 16.0).max(300.0));
                        ui.label(
                            RichText::new("MIXER DIGITAL LIVE — BEHRINGER FLOW 8 (USB IN 1–8)")
                                .size(scaled(11.5, font_scale))
                                .strong()
                                .color(TEXT_MUTED),
                        );
                        ui.add_space(4.0);

                        let visible_indices: Vec<usize> = if grouped {
                            vec![0, 1, 2, 3, 4, 6]
                        } else {
                            (0..MINIMIX_STRIPS).collect()
                        };
                        let total_cols = visible_indices.len() + 2; // + DJ DECKS + SAMPLER
                        let col_gap = 5.0;
                        let strip_w = ((ui.available_width() - col_gap * (total_cols as f32 - 1.0))
                            / total_cols as f32)
                            .clamp(68.0, 120.0);
                        let strip_h = (total_h - 56.0).max(260.0);

                        ScrollArea::horizontal()
                            .id_salt("minimix_strips_scroll")
                            .show(ui, |ui| {
                                ui.horizontal_top(|ui| {
                                    ui.spacing_mut().item_spacing.x = col_gap;
                                    for ch_idx in visible_indices {
                                        let is_sel = ui_state.selected_channel == ch_idx;
                                        let label_tag = if grouped && ch_idx == 4 {
                                            "CH 5/6"
                                        } else if grouped && ch_idx == 6 {
                                            "CH 7/8"
                                        } else {
                                            match ch_idx {
                                                0 => "CH 1",
                                                1 => "CH 2",
                                                2 => "CH 3",
                                                3 => "CH 4",
                                                4 => "CH 5",
                                                5 => "CH 6",
                                                6 => "CH 7",
                                                _ => "CH 8",
                                            }
                                        };
                                        let peaks = audio.minimix.shared.channel_peaks(ch_idx);
                                        let is_primary = cfg.primary_mic_channel == ch_idx;
                                        let ch = &mut cfg.channels[ch_idx];
                                        let mut changed = false;

                                        let resp = Frame::new()
                                            .fill(if is_sel {
                                                Color32::from_rgb(26, 33, 42)
                                            } else {
                                                BG_ELEVATED
                                            })
                                            .stroke(Stroke::new(
                                                if is_sel { 1.8_f32 } else { 1.0_f32 },
                                                if is_sel { DECK_A } else { BORDER_SUBTLE },
                                            ))
                                            .corner_radius(8.0)
                                            .inner_margin(Vec2::new(5.0, 6.0))
                                            .show(ui, |ui| {
                                                ui.set_width(strip_w - 12.0);
                                                ui.set_min_height(strip_h - 14.0);
                                                ui.vertical_centered(|ui| {
                                                    let hdr_col = if is_sel { DECK_A } else { TEXT_PRIMARY };
                                                    if ui
                                                        .add(
                                                            Button::new(
                                                                RichText::new(if is_primary {
                                                                    format!("{label_tag} ★")
                                                                } else {
                                                                    label_tag.to_string()
                                                                })
                                                                .size(scaled(11.0, font_scale))
                                                                .strong()
                                                                .color(hdr_col),
                                                            )
                                                            .frame(false),
                                                        )
                                                        .on_hover_text("Selecionar canal para editar FX no Rack")
                                                        .clicked()
                                                    {
                                                        ui_state.selected_channel = ch_idx;
                                                    }

                                                    let short_n: String = ch.name.chars().take(11).collect();
                                                    ui.label(
                                                        RichText::new(short_n)
                                                            .size(scaled(9.8, font_scale))
                                                            .color(if ch.enabled {
                                                                TEXT_SECONDARY
                                                            } else {
                                                                TEXT_MUTED
                                                            }),
                                                    );

                                                    // Toggle ATIVO + modo INSERT/WET
                                                    let mode_col = if !ch.enabled {
                                                        TEXT_MUTED
                                                    } else if ch.route_mode == ChannelRouteMode::Insert {
                                                        KEY_LOCK_GREEN
                                                    } else {
                                                        AUTOMIX_PURPLE
                                                    };
                                                    let mode_resp = ui
                                                        .add(
                                                            Button::new(
                                                                RichText::new(if ch.enabled {
                                                                    ch.route_mode.label_short()
                                                                } else {
                                                                    "OFF"
                                                                })
                                                                .size(scaled(9.2, font_scale))
                                                                .strong()
                                                                .color(mode_col),
                                                            )
                                                            .fill(BG_INPUT)
                                                            .min_size(Vec2::new(strip_w - 18.0, 20.0)),
                                                        )
                                                        .on_hover_text("Clique: alterna INSERT ↔ WET ONLY (botão direito: ligar/desligar canal)");
                                                    if mode_resp.secondary_clicked() {
                                                        ch.enabled = !ch.enabled;
                                                        ui_state.selected_channel = ch_idx;
                                                        changed = true;
                                                    } else if mode_resp.clicked() {
                                                        if !ch.enabled {
                                                            ch.enabled = true;
                                                        } else {
                                                            ch.route_mode = match ch.route_mode {
                                                                ChannelRouteMode::Insert => ChannelRouteMode::WetOnly,
                                                                ChannelRouteMode::WetOnly => ChannelRouteMode::Insert,
                                                            };
                                                        }
                                                        ui_state.selected_channel = ch_idx;
                                                        changed = true;
                                                    }

                                                    ui.add_space(3.0);

                                                    let btn_w = (strip_w - 22.0) * 0.5;
                                                    ui.horizontal(|ui| {
                                                        ui.spacing_mut().item_spacing.x = 3.0;
                                                        if ui
                                                            .add(
                                                                Button::new(
                                                                    RichText::new("M")
                                                                        .size(scaled(10.0, font_scale))
                                                                        .strong()
                                                                        .color(if ch.mute { Color32::WHITE } else { TEXT_SECONDARY }),
                                                                )
                                                                .fill(if ch.mute { WARN_RED_BTN } else { BG_INPUT })
                                                                .min_size(Vec2::new(btn_w, 20.0)),
                                                            )
                                                            .on_hover_text("Mute")
                                                            .clicked()
                                                        {
                                                            ch.mute = !ch.mute;
                                                            changed = true;
                                                        }
                                                        if ui
                                                            .add(
                                                                Button::new(
                                                                    RichText::new("S")
                                                                        .size(scaled(10.0, font_scale))
                                                                        .strong()
                                                                        .color(if ch.solo { DARK_TEXT_ON_ACCENT } else { TEXT_SECONDARY }),
                                                                )
                                                                .fill(if ch.solo { WARN_AMBER } else { BG_INPUT })
                                                                .min_size(Vec2::new(btn_w, 20.0)),
                                                            )
                                                            .on_hover_text("Solo")
                                                            .clicked()
                                                        {
                                                            ch.solo = !ch.solo;
                                                            changed = true;
                                                        }
                                                    });

                                                    ui.horizontal(|ui| {
                                                        ui.spacing_mut().item_spacing.x = 3.0;
                                                        if ui
                                                            .add(
                                                                Button::new(
                                                                    RichText::new("PFL")
                                                                        .size(scaled(9.0, font_scale))
                                                                        .strong()
                                                                        .color(if ch.pfl { DARK_TEXT_ON_ACCENT } else { TEXT_SECONDARY }),
                                                                )
                                                                .fill(if ch.pfl { DECK_A } else { BG_INPUT })
                                                                .min_size(Vec2::new(btn_w, 20.0)),
                                                            )
                                                            .on_hover_text("Pré-escuta no Fone (USB OUT 3/4)")
                                                            .clicked()
                                                        {
                                                            ch.pfl = !ch.pfl;
                                                            changed = true;
                                                        }
                                                        if ui
                                                            .add(
                                                                Button::new(
                                                                    RichText::new("TEL")
                                                                        .size(scaled(9.0, font_scale))
                                                                        .strong()
                                                                        .color(if ch.phone_enabled { DARK_TEXT_ON_ACCENT } else { WARN_AMBER }),
                                                                )
                                                                .fill(if ch.phone_enabled { WARN_AMBER } else { BG_INPUT })
                                                                .min_size(Vec2::new(btn_w, 20.0)),
                                                            )
                                                            .on_hover_text("Ativar/Desativar Voz de Telefone neste canal")
                                                            .clicked()
                                                        {
                                                            ch.phone_enabled = !ch.phone_enabled;
                                                            ui_state.selected_channel = ch_idx;
                                                            changed = true;
                                                        }
                                                    });

                                                    if ui
                                                        .add(
                                                            Button::new(
                                                                RichText::new("DUCK")
                                                                    .size(scaled(9.2, font_scale))
                                                                    .strong()
                                                                    .color(if ch.duck_enabled { DARK_TEXT_ON_ACCENT } else { AUTOMIX_PURPLE }),
                                                            )
                                                            .fill(if ch.duck_enabled { AUTOMIX_PURPLE } else { BG_INPUT })
                                                            .min_size(Vec2::new(strip_w - 18.0, 20.0)),
                                                        )
                                                        .on_hover_text("Auto-Ducking (abaixa música dos Decks ao falar)")
                                                        .clicked()
                                                    {
                                                        ch.duck_enabled = !ch.duck_enabled;
                                                        changed = true;
                                                    }

                                                    ui.add_space(5.0);

                                                    let fader_h = (strip_h - 175.0).clamp(80.0, 200.0);
                                                    ui.horizontal(|ui| {
                                                        ui.spacing_mut().slider_width = fader_h;
                                                        let fr = ui
                                                            .add(
                                                                Slider::new(&mut ch.fader_db, -60.0..=6.0)
                                                                    .vertical()
                                                                    .show_value(false)
                                                                    .step_by(0.5),
                                                            )
                                                            .on_hover_text("Fader do canal (duplo clique = 0 dB)");
                                                        if slider_reset_on_double_click(ui, &fr, &mut ch.fader_db, 0.0) {
                                                            changed = true;
                                                        }
                                                        draw_vu_meter(ui, peaks.0, peaks.1, 18.0, fader_h);
                                                    });

                                                    ui.label(
                                                        RichText::new(db_slider_label(ch.fader_db))
                                                            .size(scaled(10.0, font_scale))
                                                            .monospace()
                                                            .color(TEXT_SECONDARY),
                                                    );
                                                });
                                            })
                                            .response;
                                        if resp.clicked() {
                                            ui_state.selected_channel = ch_idx;
                                        }
                                        if changed {
                                            actions.push(MiniMixUiAction::ChannelChanged(ch_idx));
                                            actions.push(MiniMixUiAction::SaveConfig);
                                        }
                                    }

                                    // Retorno visual: DJ DECKS
                                    let (ml, mr) = audio.mixer.master_peaks();
                                    let mut master_v = audio.mixer.master_vol();
                                    Frame::new()
                                        .fill(Color32::from_rgb(20, 26, 32))
                                        .stroke(Stroke::new(1.0_f32, DECK_A))
                                        .corner_radius(8.0)
                                        .inner_margin(Vec2::new(5.0, 6.0))
                                        .show(ui, |ui| {
                                            ui.set_width(strip_w - 12.0);
                                            ui.set_min_height(strip_h - 14.0);
                                            ui.vertical_centered(|ui| {
                                                ui.label(RichText::new("DECKS").size(scaled(11.0, font_scale)).strong().color(DECK_A));
                                                ui.label(RichText::new("Master").size(scaled(9.8, font_scale)).color(TEXT_MUTED));
                                                ui.add_space(68.0);
                                                let fh = (strip_h - 175.0).clamp(80.0, 200.0);
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().slider_width = fh;
                                                    let mr_resp = ui.add(
                                                        Slider::new(&mut master_v, 0.0..=1.25)
                                                            .vertical()
                                                            .show_value(false),
                                                    );
                                                    if slider_reset_on_double_click(ui, &mr_resp, &mut master_v, 1.0) {
                                                        audio.mixer.set_master_vol(master_v);
                                                    }
                                                    draw_vu_meter(ui, ml, mr, 18.0, fh);
                                                });
                                                ui.label(
                                                    RichText::new(format!("{}%", (master_v * 100.0).round() as i32))
                                                        .size(scaled(10.0, font_scale))
                                                        .monospace()
                                                        .color(DECK_A),
                                                );
                                            });
                                        });

                                    // Retorno visual: SAMPLER
                                    let (sl, sr) = audio.sampler.shared.peaks();
                                    let mut sp_v = audio.sampler.shared.master_vol();
                                    Frame::new()
                                        .fill(Color32::from_rgb(28, 22, 34))
                                        .stroke(Stroke::new(1.0_f32, AUTOMIX_PURPLE))
                                        .corner_radius(8.0)
                                        .inner_margin(Vec2::new(5.0, 6.0))
                                        .show(ui, |ui| {
                                            ui.set_width(strip_w - 12.0);
                                            ui.set_min_height(strip_h - 14.0);
                                            ui.vertical_centered(|ui| {
                                                ui.label(RichText::new("SAMPLE").size(scaled(11.0, font_scale)).strong().color(AUTOMIX_PURPLE));
                                                ui.label(RichText::new("Carimbos").size(scaled(9.8, font_scale)).color(TEXT_MUTED));
                                                ui.add_space(68.0);
                                                let fh = (strip_h - 175.0).clamp(80.0, 200.0);
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().slider_width = fh;
                                                    let sr_resp = ui.add(
                                                        Slider::new(&mut sp_v, 0.0..=1.5)
                                                            .vertical()
                                                            .show_value(false),
                                                    );
                                                    if slider_reset_on_double_click(ui, &sr_resp, &mut sp_v, 1.0) {
                                                        audio.sampler.shared.set_master_vol(sp_v);
                                                    }
                                                    draw_vu_meter(ui, sl, sr, 18.0, fh);
                                                });
                                                ui.label(
                                                    RichText::new(format!("{}%", (sp_v * 100.0).round() as i32))
                                                        .size(scaled(10.0, font_scale))
                                                        .monospace()
                                                        .color(AUTOMIX_PURPLE),
                                                );
                                            });
                                        });
                                });
                            });
                    });
            },
        );

        ui.add_space(8.0);

        // DIREITA: Rack FX Individual do Canal Selecionado
        ui.allocate_ui_with_layout(
            Vec2::new(rack_w, total_h),
            Layout::top_down(Align::Min),
            |ui| {
                Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(10.0)
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height((total_h - 20.0).max(300.0));

                        let ch = &mut cfg.channels[sel];
                        let gr_db = audio.minimix.shared.channel_gr_db(sel);
                        let mut changed = false;

                        ui.horizontal(|ui| {
                            let rack_ch_lbl = if grouped && sel == 4 {
                                "RACK FX — CH 5/6".to_string()
                            } else if grouped && sel == 6 {
                                "RACK FX — CH 7/8".to_string()
                            } else {
                                format!("RACK FX — CH {}", sel + 1)
                            };
                            ui.label(
                                RichText::new(rack_ch_lbl)
                                    .size(scaled(12.5, font_scale))
                                    .strong()
                                    .color(DECK_A),
                            );
                            if ui
                                .add(TextEdit::singleline(&mut ch.name).desired_width(110.0))
                                .changed()
                            {
                                changed = true;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new(if ch.fx_bypass { "BYPASS" } else { "FX ON" })
                                                .size(scaled(10.0, font_scale))
                                                .strong()
                                                .color(if ch.fx_bypass { Color32::WHITE } else { DARK_TEXT_ON_ACCENT }),
                                        )
                                        .fill(if ch.fx_bypass { WARN_RED_BTN } else { KEY_LOCK_GREEN }),
                                    )
                                    .clicked()
                                {
                                    ch.fx_bypass = !ch.fx_bypass;
                                    changed = true;
                                }
                                let is_prim = cfg.primary_mic_channel == sel;
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new(if is_prim { "★ Principal" } else { "☆ Principal" })
                                                .size(scaled(10.0, font_scale)),
                                        )
                                        .fill(if is_prim { BG_ELEVATED } else { BG_INPUT }),
                                    )
                                    .on_hover_text("Define qual canal é controlado pelos botões rápidos MIC/TEL/DUCK do topo")
                                    .clicked()
                                {
                                    cfg.primary_mic_channel = sel;
                                    actions.push(MiniMixUiAction::SaveConfig);
                                }
                            });
                        });

                        ui.add_space(4.0);
                        // Presets 1 clique
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                            for &preset in ChannelPreset::ALL {
                                let highlight = matches!(preset, ChannelPreset::VozTelefone | ChannelPreset::Megafone)
                                    && ch.phone_enabled
                                    && ((preset == ChannelPreset::VozTelefone && ch.phone_mode() == TelephoneMode::Telefone)
                                        || (preset == ChannelPreset::Megafone && ch.phone_mode() == TelephoneMode::Megafone));
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new(preset.label_pt())
                                                .size(scaled(10.5, font_scale))
                                                .color(if highlight { DARK_TEXT_ON_ACCENT } else { TEXT_PRIMARY }),
                                        )
                                        .fill(if highlight { WARN_AMBER } else { BG_ELEVATED }),
                                    )
                                    .clicked()
                                {
                                    ch.apply_preset(preset);
                                    changed = true;
                                }
                            }
                        });

                        ui.add_space(5.0);
                        draw_eq_curve_graph(
                            ui,
                            ch,
                            audio.status.sample_rate.max(44_100) as f64,
                            scaled(96.0, font_scale),
                        );
                        ui.add_space(4.0);

                        ScrollArea::vertical()
                            .id_salt("minimix_rack_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 5.0;

                                // Entrada & EQ 4 bandas + HPF
                                Frame::new()
                                    .fill(BG_INPUT)
                                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                    .corner_radius(7.0)
                                    .inner_margin(7.0)
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            changed |= ui.checkbox(&mut ch.enabled, "Canal ativo").changed();
                                            changed |= ui.checkbox(&mut ch.phase_invert, "Ø Fase").changed();
                                            ui.label("Trim:");
                                            ui.spacing_mut().slider_width = 72.0;
                                            let tr = ui.add(Slider::new(&mut ch.trim_db, -12.0..=24.0).suffix(" dB"));
                                            if slider_reset_on_double_click(ui, &tr, &mut ch.trim_db, 0.0) {
                                                changed = true;
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            changed |= ui.checkbox(&mut ch.hpf_enabled, "HPF").changed();
                                            ui.spacing_mut().slider_width = 92.0;
                                            if ui.add(Slider::new(&mut ch.hpf_hz, 40.0..=250.0).suffix(" Hz")).changed() {
                                                changed = true;
                                            }
                                        });
                                        ui.spacing_mut().slider_width = 98.0;
                                        let r_low = ui.add(
                                            Slider::new(&mut ch.eq_low_db, -18.0..=18.0)
                                                .text("Graves 110Hz")
                                                .suffix(" dB"),
                                        );
                                        changed |= slider_reset_on_double_click(ui, &r_low, &mut ch.eq_low_db, 0.0);
                                        let r_lmid = ui.add(
                                            Slider::new(&mut ch.eq_low_mid_db, -18.0..=18.0)
                                                .text("Méd-Gr 420Hz")
                                                .suffix(" dB"),
                                        );
                                        changed |= slider_reset_on_double_click(ui, &r_lmid, &mut ch.eq_low_mid_db, 0.0);
                                        let r_hmid = ui.add(
                                            Slider::new(&mut ch.eq_high_mid_db, -18.0..=18.0)
                                                .text("Presença 2.4k")
                                                .suffix(" dB"),
                                        );
                                        changed |= slider_reset_on_double_click(ui, &r_hmid, &mut ch.eq_high_mid_db, 0.0);
                                        let r_high = ui.add(
                                            Slider::new(&mut ch.eq_high_db, -18.0..=18.0)
                                                .text("Agudos 8kHz")
                                                .suffix(" dB"),
                                        );
                                        changed |= slider_reset_on_double_click(ui, &r_high, &mut ch.eq_high_db, 0.0);
                                    });

                                // Anti-Microfonia (EQ Corretivo Notch separado do EQ principal)
                                Frame::new()
                                    .fill(BG_INPUT)
                                    .stroke(Stroke::new(
                                        1.0_f32,
                                        if ch.afb_learn_enabled {
                                            WARN_RED
                                        } else if ch.afb_eq_enabled && !ch.afb_notches.is_empty() {
                                            KEY_LOCK_GREEN
                                        } else {
                                            BORDER_SUBTLE
                                        },
                                    ))
                                    .corner_radius(7.0)
                                    .inner_margin(7.0)
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            let learn_lbl = if ch.afb_learn_enabled {
                                                "🔍 BUSCANDO..."
                                            } else {
                                                "🔍 Buscar"
                                            };
                                            if ui
                                                .add(
                                                    Button::new(
                                                        RichText::new(learn_lbl)
                                                            .size(scaled(11.0, font_scale))
                                                            .strong()
                                                            .color(if ch.afb_learn_enabled {
                                                                Color32::WHITE
                                                            } else {
                                                                WARN_AMBER
                                                            }),
                                                    )
                                                    .fill(if ch.afb_learn_enabled {
                                                        WARN_RED_BTN
                                                    } else {
                                                        BG_ELEVATED
                                                    }),
                                                )
                                                .on_hover_text(
                                                    "Liga o monitoramento para identificar e atenuar apitos de microfonia. Desligue depois para parar o monitoramento mantendo o EQ Corretivo salvo.",
                                                )
                                                .clicked()
                                            {
                                                ch.afb_learn_enabled = !ch.afb_learn_enabled;
                                                if ch.afb_learn_enabled {
                                                    ch.afb_eq_enabled = true;
                                                }
                                                changed = true;
                                            }

                                            let eq_col = if ch.afb_eq_enabled {
                                                KEY_LOCK_GREEN
                                            } else {
                                                TEXT_MUTED
                                            };
                                            let eq_locked_on = ch.afb_learn_enabled;
                                            ui.add_enabled_ui(!eq_locked_on, |ui| {
                                                changed |= ui
                                                    .checkbox(
                                                        &mut ch.afb_eq_enabled,
                                                        RichText::new("🛡 EQ Corretivo")
                                                            .size(scaled(11.0, font_scale))
                                                            .strong()
                                                            .color(eq_col),
                                                    )
                                                    .on_hover_text(
                                                        "Ativa ou desativa os cortes anti-microfonia sem alterar o EQ principal (travado ligado enquanto BUSCAR está ativo)",
                                                    )
                                                    .changed();
                                            });

                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add_enabled(
                                                            !ch.afb_notches.is_empty(),
                                                            Button::new(
                                                                RichText::new("Limpar")
                                                                    .size(scaled(10.5, font_scale)),
                                                            ),
                                                        )
                                                        .clicked()
                                                    {
                                                        ch.afb_notches.clear();
                                                        actions.push(MiniMixUiAction::ClearAfbNotches(sel));
                                                        actions.push(MiniMixUiAction::SaveConfig);
                                                    }
                                                },
                                            );
                                        });

                                        if ch.fx_bypass {
                                            ui.label(
                                                RichText::new("⚠ FX BYPASS ativo — EQ Corretivo pausado neste canal")
                                                    .size(scaled(10.0, font_scale))
                                                    .color(WARN_AMBER),
                                            );
                                        }

                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("Sensib.:")
                                                    .size(scaled(10.5, font_scale))
                                                    .color(TEXT_MUTED),
                                            );
                                            for (sv, sl) in
                                                [(0u8, "Suave"), (1, "Normal"), (2, "Agressivo")]
                                            {
                                                let act = ch.afb_sensitivity == sv;
                                                if ui
                                                    .add(
                                                        Button::new(
                                                            RichText::new(sl)
                                                                .size(scaled(10.0, font_scale))
                                                                .color(if act {
                                                                    DARK_TEXT_ON_ACCENT
                                                                } else {
                                                                    TEXT_PRIMARY
                                                                }),
                                                        )
                                                        .fill(if act {
                                                            DECK_A
                                                        } else {
                                                            BG_ELEVATED
                                                        }),
                                                    )
                                                    .clicked()
                                                {
                                                    ch.afb_sensitivity = sv;
                                                    changed = true;
                                                }
                                            }
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{}/{} cortes",
                                                            ch.afb_notches.len(),
                                                            MAX_AFB_NOTCHES
                                                        ))
                                                        .size(scaled(10.5, font_scale))
                                                        .color(TEXT_MUTED),
                                                    );
                                                },
                                            );
                                        });

                                        if ch.afb_notches.is_empty() {
                                            let msg = if ch.afb_learn_enabled {
                                                "Ouvindo microfone... aguardando apito de microfonia"
                                            } else {
                                                "Sem cortes salvos. Clique em 🔍 Buscar na passagem de som."
                                            };
                                            ui.label(
                                                RichText::new(msg)
                                                    .size(scaled(10.5, font_scale))
                                                    .color(if ch.afb_learn_enabled {
                                                        WARN_AMBER
                                                    } else {
                                                        TEXT_MUTED
                                                    }),
                                            );
                                        } else {
                                            let mut remove_idx = None;
                                            ui.horizontal_wrapped(|ui| {
                                                for (ni, n) in ch.afb_notches.iter().enumerate() {
                                                    let freq_lbl = if n.freq_hz >= 1000.0 {
                                                        format!("{:.2}k", n.freq_hz / 1000.0)
                                                    } else {
                                                        format!("{:.0}Hz", n.freq_hz)
                                                    };
                                                    let chip = format!(
                                                        "{freq_lbl} ({:.0}dB) ✖",
                                                        n.depth_db
                                                    );
                                                    if ui
                                                        .add(
                                                            Button::new(
                                                                RichText::new(chip)
                                                                    .size(scaled(10.0, font_scale))
                                                                    .color(KEY_LOCK_GREEN),
                                                            )
                                                            .fill(BG_ELEVATED),
                                                        )
                                                        .on_hover_text("Clique para remover este corte")
                                                        .clicked()
                                                    {
                                                        remove_idx = Some(ni);
                                                    }
                                                }
                                            });
                                            if let Some(ri) = remove_idx {
                                                ch.afb_notches.remove(ri);
                                                actions.push(MiniMixUiAction::SetAfbNotches(sel));
                                                actions.push(MiniMixUiAction::SaveConfig);
                                            }
                                        }
                                    });

                                // Voz de Telefone / Rádio / Megafone
                                Frame::new()
                                    .fill(BG_INPUT)
                                    .stroke(Stroke::new(1.0_f32, if ch.phone_enabled { WARN_AMBER } else { BORDER_SUBTLE }))
                                    .corner_radius(7.0)
                                    .inner_margin(7.0)
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            let phone_col = if ch.phone_enabled { WARN_AMBER } else { TEXT_PRIMARY };
                                            changed |= ui
                                                .checkbox(
                                                    &mut ch.phone_enabled,
                                                    RichText::new("📞 VOZ TELEFONE / RÁDIO / MEGAFONE")
                                                        .strong()
                                                        .color(phone_col),
                                                )
                                                .changed();
                                        });
                                        ui.horizontal(|ui| {
                                            for m in [
                                                TelephoneMode::Telefone,
                                                TelephoneMode::RadioAm,
                                                TelephoneMode::Megafone,
                                            ] {
                                                let act = ch.phone_mode() == m;
                                                if ui
                                                    .add(
                                                        Button::new(
                                                            RichText::new(m.label_pt())
                                                                .size(scaled(10.5, font_scale))
                                                                .color(if act { DARK_TEXT_ON_ACCENT } else { TEXT_PRIMARY }),
                                                        )
                                                        .fill(if act { WARN_AMBER } else { BG_ELEVATED }),
                                                    )
                                                    .clicked()
                                                {
                                                    ch.phone_mode_idx = m.as_u8();
                                                    ch.phone_enabled = true;
                                                    changed = true;
                                                }
                                            }
                                        });
                                        ui.spacing_mut().slider_width = 110.0;
                                        changed |= ui.add(Slider::new(&mut ch.phone_drive, 0.0..=1.0).text("Drive")).changed();
                                        changed |= ui.add(Slider::new(&mut ch.phone_mix, 0.0..=1.0).text("Mix")).changed();
                                    });

                                // Gate & Compressor Vocal
                                Frame::new()
                                    .fill(BG_INPUT)
                                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                    .corner_radius(7.0)
                                    .inner_margin(7.0)
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            changed |= ui.checkbox(&mut ch.gate_enabled, "Noise Gate").changed();
                                            ui.spacing_mut().slider_width = 96.0;
                                            changed |= ui.add(Slider::new(&mut ch.gate_thresh_db, -70.0..=-10.0).suffix(" dB")).changed();
                                        });
                                        ui.horizontal(|ui| {
                                            changed |= ui.checkbox(&mut ch.comp_enabled, "Compressor Vocal").changed();
                                            ui.label(
                                                RichText::new(format!("GR -{gr_db:.1} dB"))
                                                    .monospace()
                                                    .color(if gr_db > 3.0 { WARN_AMBER } else { KEY_LOCK_GREEN }),
                                            );
                                        });
                                        ui.spacing_mut().slider_width = 100.0;
                                        changed |= ui.add(Slider::new(&mut ch.comp_thresh_db, -40.0..=0.0).text("Threshold").suffix(" dB")).changed();
                                        changed |= ui.add(Slider::new(&mut ch.comp_ratio, 1.0..=12.0).text("Ratio").suffix(":1")).changed();
                                        changed |= ui.add(Slider::new(&mut ch.comp_makeup_db, 0.0..=18.0).text("Make-up").suffix(" dB")).changed();
                                    });

                                // Reverb Estéreo
                                Frame::new()
                                    .fill(BG_INPUT)
                                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                    .corner_radius(7.0)
                                    .inner_margin(7.0)
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            changed |= ui.checkbox(&mut ch.reverb_enabled, RichText::new("REVERB").strong()).changed();
                                            for rt in [ReverbType::Room, ReverbType::Hall, ReverbType::Plate, ReverbType::Arena] {
                                                let act = ch.reverb_type() == rt;
                                                if ui
                                                    .add(
                                                        Button::new(
                                                            RichText::new(rt.label_pt())
                                                                .size(scaled(10.0, font_scale))
                                                                .strong()
                                                                .color(if act {
                                                                    DARK_TEXT_ON_ACCENT
                                                                } else {
                                                                    TEXT_PRIMARY
                                                                }),
                                                        )
                                                        .fill(if act { DECK_A } else { BG_ELEVATED }),
                                                    )
                                                    .clicked()
                                                {
                                                    ch.reverb_type_idx = rt.as_u8();
                                                    ch.reverb_enabled = true;
                                                    changed = true;
                                                }
                                            }
                                        });
                                        ui.spacing_mut().slider_width = 108.0;
                                        changed |= ui.add(Slider::new(&mut ch.reverb_decay, 0.1..=0.95).text("Decay")).changed();
                                        changed |= ui.add(Slider::new(&mut ch.reverb_damping, 0.05..=0.95).text("Damp")).changed();
                                        changed |= ui.add(Slider::new(&mut ch.reverb_pre_delay_ms, 0.0..=80.0).text("Pre-Delay").suffix(" ms")).changed();
                                        changed |= ui.add(Slider::new(&mut ch.reverb_mix, 0.0..=1.0).text("Mix")).changed();
                                    });

                                // Delay Estéreo + BPM Sync + Echo Hold
                                Frame::new()
                                    .fill(BG_INPUT)
                                    .stroke(Stroke::new(1.0_f32, if ch.delay_echo_hold { AUTOMIX_PURPLE } else { BORDER_SUBTLE }))
                                    .corner_radius(7.0)
                                    .inner_margin(7.0)
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            changed |= ui.checkbox(&mut ch.delay_enabled, RichText::new("DELAY").strong()).changed();
                                            changed |= ui.checkbox(&mut ch.delay_ping_pong, "Ping-Pong").changed();
                                            let hold_resp = ui.add(
                                                Button::new(
                                                    RichText::new("ECHO HOLD")
                                                        .size(scaled(10.0, font_scale))
                                                        .strong()
                                                        .color(if ch.delay_echo_hold {
                                                            DARK_TEXT_ON_ACCENT
                                                        } else {
                                                            TEXT_PRIMARY
                                                        }),
                                                )
                                                .fill(if ch.delay_echo_hold { AUTOMIX_PURPLE } else { BG_ELEVATED }),
                                            );
                                            let down = hold_resp.is_pointer_button_down_on();
                                            if down != ch.delay_echo_hold {
                                                ch.delay_echo_hold = down;
                                                changed = true;
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("Sync:");
                                            for div in [
                                                DelaySyncDiv::Off,
                                                DelaySyncDiv::Eighth,
                                                DelaySyncDiv::Quarter,
                                                DelaySyncDiv::DottedEighth,
                                                DelaySyncDiv::Half,
                                            ] {
                                                let act = ch.delay_sync() == div;
                                                if ui
                                                    .add(
                                                        Button::new(
                                                            RichText::new(div.label_pt())
                                                                .size(scaled(9.8, font_scale))
                                                                .strong()
                                                                .color(if act {
                                                                    DARK_TEXT_ON_ACCENT
                                                                } else {
                                                                    TEXT_PRIMARY
                                                                }),
                                                        )
                                                        .fill(if act { DECK_A } else { BG_ELEVATED }),
                                                    )
                                                    .clicked()
                                                {
                                                    ch.delay_sync_idx = div.as_u8();
                                                    changed = true;
                                                }
                                            }
                                        });
                                        ui.spacing_mut().slider_width = 108.0;
                                        if ch.delay_sync() == DelaySyncDiv::Off {
                                            changed |= ui.add(Slider::new(&mut ch.delay_time_ms, 20.0..=1200.0).text("Tempo").suffix(" ms")).changed();
                                        }
                                        changed |= ui.add(Slider::new(&mut ch.delay_feedback, 0.0..=0.88).text("Feedback")).changed();
                                        changed |= ui.add(Slider::new(&mut ch.delay_mix, 0.0..=1.0).text("Mix")).changed();
                                    });

                                // Auto-Ducking
                                Frame::new()
                                    .fill(BG_INPUT)
                                    .stroke(Stroke::new(1.0_f32, if ch.duck_enabled { AUTOMIX_PURPLE } else { BORDER_SUBTLE }))
                                    .corner_radius(7.0)
                                    .inner_margin(7.0)
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            changed |= ui.checkbox(&mut ch.duck_enabled, RichText::new("AUTO-DUCKING (Talkover)").strong().color(AUTOMIX_PURPLE)).changed();
                                            let dg = audio.minimix.shared.duck_gain();
                                            let duck_db = if dg >= 0.995 { 0.0 } else { 20.0 * dg.log10() };
                                            if duck_db < -0.2 {
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    ui.label(
                                                        RichText::new(format!("{duck_db:.1} dB"))
                                                            .monospace()
                                                            .size(scaled(10.5, font_scale))
                                                            .strong()
                                                            .color(WARN_AMBER),
                                                    );
                                                });
                                            }
                                        });
                                        ui.spacing_mut().slider_width = 100.0;
                                        changed |= ui.add(Slider::new(&mut ch.duck_atten_db, 3.0..=18.0).text("Atenuação").suffix(" dB")).changed();
                                        changed |= ui.add(Slider::new(&mut ch.duck_thresh_db, -45.0..=-5.0).text("Sensib.").suffix(" dB")).changed();
                                        changed |= ui.add(Slider::new(&mut ch.duck_release_ms, 120.0..=1500.0).text("Release").suffix(" ms")).changed();
                                    });
                            });

                        if changed {
                            actions.push(MiniMixUiAction::ChannelChanged(sel));
                            actions.push(MiniMixUiAction::SaveConfig);
                        }
                    });
            },
        );
    });

    actions
}

/// Painel lateral direito `EFEITOS` (Sideview da aba `DJ DECKS`).
/// Controla rapidamente FX dos Decks A/B **e** atalhos de FX da FLOW 8 (Voz de Telefone, Reverb, Delay, Duck).
pub fn draw_sideview_effects_panel(
    ui: &mut Ui,
    audio: &AudioEngine,
    mm_cfg: &mut MiniMixConfig,
    ui_state: &mut MiniMixUiState,
    font_scale: f32,
) -> Vec<MiniMixUiAction> {
    let mut actions = Vec::new();

    // Seletor de alvo: Deck A | Deck B | Mic FLOW 8
    let deck_a_fx_on = audio.deck_fx(DeckId::A).any_active();
    let deck_b_fx_on = audio.deck_fx(DeckId::B).any_active();
    let live_bpm = f32::from_bits(audio.live_bpm_bits.load(Ordering::Relaxed)).clamp(40.0, 240.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().button_padding = Vec2::new(4.0, 3.0);
        let bw = ((ui.available_width() - 8.0) / 3.0).max(60.0);
        for (target, label, accent, fx_on) in [
            (SideEffectsTarget::DeckA, "DECK A", DECK_A, deck_a_fx_on),
            (SideEffectsTarget::DeckB, "DECK B", DECK_B_TEXT, deck_b_fx_on),
            (SideEffectsTarget::MicFlow8, "MIC FLOW 8", KEY_LOCK_GREEN, false),
        ] {
            let active = ui_state.side_target == target;
            let text = if fx_on {
                format!("● {label}")
            } else {
                label.to_string()
            };
            if ui
                .add(
                    Button::new(
                        RichText::new(text)
                            .size(scaled(10.5, font_scale))
                            .strong()
                            .color(if active { DARK_TEXT_ON_ACCENT } else { accent }),
                    )
                    .fill(if active { accent } else { BG_ELEVATED })
                    .min_size(Vec2::new(bw, scaled(25.0, font_scale))),
                )
                .clicked()
            {
                ui_state.side_target = target;
            }
        }
    });

    ui.add_space(5.0);

    ScrollArea::vertical()
        .id_salt("sideview_effects_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| match ui_state.side_target {
            SideEffectsTarget::DeckA => {
                draw_deck_fx_controls(ui, audio.deck_fx(DeckId::A), "DECK A", DECK_A, live_bpm, font_scale);
            }
            SideEffectsTarget::DeckB => {
                draw_deck_fx_controls(ui, audio.deck_fx(DeckId::B), "DECK B", DECK_B_TEXT, live_bpm, font_scale);
            }
            SideEffectsTarget::MicFlow8 => {
                let grouped = mm_cfg.flow8_grouped_layout;
                let max_ch = MINIMIX_STRIPS - 1;
                if ui_state.side_mic_channel > max_ch {
                    ui_state.side_mic_channel = 0;
                }
                if grouped && (ui_state.side_mic_channel == 5 || ui_state.side_mic_channel == 7) {
                    ui_state.side_mic_channel -= 1;
                }
                let ci = ui_state.side_mic_channel;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.spacing_mut().button_padding = Vec2::new(5.0, 2.0);
                    let choices: &[(usize, &str)] = if grouped {
                        &[(0, "1"), (1, "2"), (2, "3"), (3, "4"), (4, "5/6"), (6, "7/8")]
                    } else {
                        &[(0, "1"), (1, "2"), (2, "3"), (3, "4"), (4, "5"), (5, "6"), (6, "7"), (7, "8")]
                    };
                    for &(i, lbl) in choices {
                        let act = ci == i;
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(format!("CH {lbl}"))
                                        .size(scaled(9.8, font_scale))
                                        .strong()
                                        .color(if act {
                                            DARK_TEXT_ON_ACCENT
                                        } else {
                                            TEXT_PRIMARY
                                        }),
                                )
                                .fill(if act { KEY_LOCK_GREEN } else { BG_ELEVATED }),
                            )
                            .clicked()
                        {
                            ui_state.side_mic_channel = i;
                        }
                    }
                });
                ui.add_space(4.0);
                let ch = &mut mm_cfg.channels[ci];
                let mut changed = false;

                ui.horizontal_wrapped(|ui| {
                    for &preset in &[
                        ChannelPreset::Flat,
                        ChannelPreset::VozShow,
                        ChannelPreset::VozTelefone,
                        ChannelPreset::Megafone,
                    ] {
                        if ui
                            .add(Button::new(
                                RichText::new(preset.label_pt()).size(scaled(10.5, font_scale)),
                            ))
                            .clicked()
                        {
                            ch.apply_preset(preset);
                            changed = true;
                        }
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            Button::new(
                                RichText::new("📞 TELEFONE")
                                    .strong()
                                    .color(if ch.phone_enabled { DARK_TEXT_ON_ACCENT } else { WARN_AMBER }),
                            )
                            .fill(if ch.phone_enabled { WARN_AMBER } else { BG_ELEVATED }),
                        )
                        .clicked()
                    {
                        ch.phone_enabled = !ch.phone_enabled;
                        changed = true;
                    }
                    if ui
                        .add(
                            Button::new(
                                RichText::new("DUCK")
                                    .strong()
                                    .color(if ch.duck_enabled { DARK_TEXT_ON_ACCENT } else { AUTOMIX_PURPLE }),
                            )
                            .fill(if ch.duck_enabled { AUTOMIX_PURPLE } else { BG_ELEVATED }),
                        )
                        .clicked()
                    {
                        ch.duck_enabled = !ch.duck_enabled;
                        changed = true;
                    }
                    if ui
                        .add(
                            Button::new(
                                RichText::new("MUTE")
                                    .strong()
                                    .color(if ch.mute { Color32::WHITE } else { DECK_B_TEXT }),
                            )
                            .fill(if ch.mute { WARN_RED_BTN } else { BG_ELEVATED }),
                        )
                        .clicked()
                    {
                        ch.mute = !ch.mute;
                        changed = true;
                    }
                });
                ui.spacing_mut().slider_width = 110.0;
                changed |= ui.checkbox(&mut ch.reverb_enabled, "Reverb").changed();
                changed |= ui.add(Slider::new(&mut ch.reverb_mix, 0.0..=1.0).text("Rev Mix")).changed();
                changed |= ui.checkbox(&mut ch.delay_enabled, format!("Delay ({live_bpm:.0} BPM)")).changed();
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.spacing_mut().button_padding = Vec2::new(5.0, 2.0);
                    for div in [
                        DelaySyncDiv::Off,
                        DelaySyncDiv::Eighth,
                        DelaySyncDiv::Quarter,
                        DelaySyncDiv::DottedEighth,
                        DelaySyncDiv::Half,
                    ] {
                        let act = ch.delay_sync() == div;
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(div.label_pt())
                                        .size(scaled(9.6, font_scale))
                                        .strong()
                                        .color(if act {
                                            DARK_TEXT_ON_ACCENT
                                        } else {
                                            TEXT_PRIMARY
                                        }),
                                )
                                .fill(if act { DECK_A } else { BG_ELEVATED }),
                            )
                            .clicked()
                        {
                            ch.delay_sync_idx = div.as_u8();
                            changed = true;
                        }
                    }
                });
                if ch.delay_sync() == DelaySyncDiv::Off {
                    changed |= ui.add(Slider::new(&mut ch.delay_time_ms, 20.0..=1200.0).text("Tempo").suffix(" ms")).changed();
                }
                changed |= ui.add(Slider::new(&mut ch.delay_mix, 0.0..=1.0).text("Dly Mix")).changed();
                let hold_resp = ui.add(
                    Button::new(
                        RichText::new("ECHO HOLD (Segurar)")
                            .strong()
                            .color(if ch.delay_echo_hold {
                                DARK_TEXT_ON_ACCENT
                            } else {
                                TEXT_PRIMARY
                            }),
                    )
                    .fill(if ch.delay_echo_hold { AUTOMIX_PURPLE } else { BG_ELEVATED })
                    .min_size(Vec2::new(ui.available_width().max(160.0), 26.0)),
                );
                let hold_down = hold_resp.is_pointer_button_down_on();
                if hold_down != ch.delay_echo_hold {
                    ch.delay_echo_hold = hold_down;
                    changed = true;
                }
                ui.add_space(4.0);
                if ui.button("🎛 Abrir Mini Mix FLOW 8 completo →").clicked() {
                    actions.push(MiniMixUiAction::SwitchToMiniMixTab);
                }
                if changed {
                    actions.push(MiniMixUiAction::ChannelChanged(ci));
                    actions.push(MiniMixUiAction::SaveConfig);
                }
            }
        });

    actions
}

fn draw_deck_fx_controls(
    ui: &mut Ui,
    fx: &DeckFxShared,
    label: &str,
    accent: Color32,
    live_bpm: f32,
    font_scale: f32,
) {
    let mut filter = f32::from_bits(fx.filter_pos_bits.load(Ordering::Relaxed));
    let mut phone_en = fx.phone_enabled.load(Ordering::Relaxed);
    let mut phone_mix = f32::from_bits(fx.phone_mix_bits.load(Ordering::Relaxed));
    let mut flanger_en = fx.flanger_enabled.load(Ordering::Relaxed);
    let mut flanger_mix = f32::from_bits(fx.flanger_mix_bits.load(Ordering::Relaxed));
    let mut delay_en = fx.delay_enabled.load(Ordering::Relaxed);
    let mut delay_sync = DelaySyncDiv::from_u8(fx.delay_sync_idx.load(Ordering::Relaxed));
    let mut delay_ms = f32::from_bits(fx.delay_time_ms_bits.load(Ordering::Relaxed));
    let mut delay_fb = f32::from_bits(fx.delay_feedback_bits.load(Ordering::Relaxed));
    let mut delay_mix = f32::from_bits(fx.delay_mix_bits.load(Ordering::Relaxed));
    let mut rev_en = fx.reverb_enabled.load(Ordering::Relaxed);
    let mut rev_mix = f32::from_bits(fx.reverb_mix_bits.load(Ordering::Relaxed));

    Frame::new()
        .fill(BG_INPUT)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(7.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("FX {label}"))
                        .size(scaled(11.5, font_scale))
                        .strong()
                        .color(accent),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Reset FX").clicked() {
                        fx.reset_all();
                        filter = 0.0;
                    }
                });
            });
            ui.add_space(3.0);

            ui.spacing_mut().slider_width = (ui.available_width() - 95.0).clamp(80.0, 180.0);
            let fr = ui
                .add(Slider::new(&mut filter, -1.0..=1.0).text("LPF ↔ HPF"))
                .on_hover_text("Duplo clique = centro (bypass)");
            if slider_reset_on_double_click(ui, &fr, &mut filter, 0.0) {
                fx.filter_pos_bits.store(filter.to_bits(), Ordering::Relaxed);
            }

            if ui.checkbox(&mut delay_en, format!("Echo / Delay ({live_bpm:.0} BPM)")).changed() {
                fx.delay_enabled.store(delay_en, Ordering::Relaxed);
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.spacing_mut().button_padding = Vec2::new(5.0, 2.0);
                for div in [
                    DelaySyncDiv::Off,
                    DelaySyncDiv::Eighth,
                    DelaySyncDiv::Quarter,
                    DelaySyncDiv::DottedEighth,
                    DelaySyncDiv::Half,
                ] {
                    let act = delay_sync == div;
                    if ui
                        .add(
                            Button::new(
                                RichText::new(div.label_pt())
                                    .size(scaled(9.6, font_scale))
                                    .strong()
                                    .color(if act {
                                        DARK_TEXT_ON_ACCENT
                                    } else {
                                        TEXT_PRIMARY
                                    }),
                            )
                            .fill(if act { DECK_A } else { BG_ELEVATED }),
                        )
                        .clicked()
                    {
                        delay_sync = div;
                        fx.delay_sync_idx.store(div.as_u8(), Ordering::Relaxed);
                    }
                }
            });
            if delay_sync == DelaySyncDiv::Off {
                if ui.add(Slider::new(&mut delay_ms, 20.0..=1200.0).text("Tempo").suffix(" ms")).changed() {
                    fx.delay_time_ms_bits.store(delay_ms.to_bits(), Ordering::Relaxed);
                }
            }
            if ui.add(Slider::new(&mut delay_fb, 0.0..=0.85).text("Feedback")).changed() {
                fx.delay_feedback_bits.store(delay_fb.to_bits(), Ordering::Relaxed);
            }
            if ui.add(Slider::new(&mut delay_mix, 0.0..=1.0).text("Echo Mix")).changed() {
                fx.delay_mix_bits.store(delay_mix.to_bits(), Ordering::Relaxed);
            }
            let deck_hold = fx.delay_echo_hold.load(Ordering::Relaxed);
            let hold_resp = ui.add(
                Button::new(
                    RichText::new("ECHO HOLD (Segurar)")
                        .strong()
                        .color(if deck_hold {
                            DARK_TEXT_ON_ACCENT
                        } else {
                            TEXT_PRIMARY
                        }),
                )
                .fill(if deck_hold {
                    AUTOMIX_PURPLE
                } else {
                    BG_ELEVATED
                })
                .min_size(Vec2::new(ui.available_width().max(150.0), 25.0)),
            );
            fx.delay_echo_hold
                .store(hold_resp.is_pointer_button_down_on(), Ordering::Relaxed);

            ui.separator();
            if ui.checkbox(&mut rev_en, "Reverb").changed() {
                fx.reverb_enabled.store(rev_en, Ordering::Relaxed);
            }
            if ui.add(Slider::new(&mut rev_mix, 0.0..=1.0).text("Rev Mix")).changed() {
                fx.reverb_mix_bits.store(rev_mix.to_bits(), Ordering::Relaxed);
            }

            ui.separator();
            if ui.checkbox(&mut flanger_en, "Flanger").changed() {
                fx.flanger_enabled.store(flanger_en, Ordering::Relaxed);
            }
            if ui.add(Slider::new(&mut flanger_mix, 0.0..=1.0).text("Flg Mix")).changed() {
                fx.flanger_mix_bits.store(flanger_mix.to_bits(), Ordering::Relaxed);
            }

            ui.separator();
            if ui.checkbox(&mut phone_en, "📞 Voz Telefone / Rádio").changed() {
                fx.phone_enabled.store(phone_en, Ordering::Relaxed);
            }
            if ui.add(Slider::new(&mut phone_mix, 0.0..=1.0).text("Tel Mix")).changed() {
                fx.phone_mix_bits.store(phone_mix.to_bits(), Ordering::Relaxed);
            }
        });
}
