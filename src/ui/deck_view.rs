use crate::audio::deck::{DeckHandle, DeckId};
use crate::library::db::TrackRecord;
use crate::ui::theme::{
    BG_ELEVATED, BG_INPUT, BG_PANEL, BORDER_SUBTLE, DARK_TEXT_ON_ACCENT, DECK_A, DECK_B,
    KEY_LOCK_GREEN, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WARN_AMBER, WARN_RED, draw_pill,
    draw_waveform, format_time, scaled,
};
use egui::{Align, Button, Color32, Frame, Layout, Pos2, Rect, RichText, Slider, Stroke, TextEdit, Ui, Vec2};
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::Instant;

pub struct DeckUiState {
    pub track: Option<TrackRecord>,
    pub waveform_peaks: Vec<u8>,
    #[allow(dead_code)]
    pub tap_times: VecDeque<Instant>,
    #[allow(dead_code)]
    pub pitch_range_pct: f32,
    pub loading: bool,
    pub is_video_only: bool,
    pub video_playing: bool,
    pub on_air_secs: f32,
    pub marked_played_this_load: bool,
    pub note_draft: String,
    pub note_track_id: Option<i64>,
}

impl Default for DeckUiState {
    fn default() -> Self {
        Self {
            track: None,
            waveform_peaks: Vec::new(),
            tap_times: VecDeque::with_capacity(8),
            pitch_range_pct: 16.0,
            loading: false,
            is_video_only: false,
            video_playing: false,
            on_air_secs: 0.0,
            marked_played_this_load: false,
            note_draft: String::new(),
            note_track_id: None,
        }
    }
}

pub enum DeckUiAction {
    SaveTrackKey {
        track_id: i64,
        pitch_st: f32,
        formant_st: f32,
        formant_auto: bool,
    },
    SetTrackQuality {
        track_id: i64,
        rating: u8,
    },
    SetTrackStageNote {
        track_id: i64,
        note: String,
    },
    Seeked(f64),
    VideoTogglePlay,
    Stopped,
}

pub fn draw_deck_panel(
    ui: &mut Ui,
    deck: &DeckHandle,
    state: &mut DeckUiState,
    automix_trigger_secs: Option<f32>,
    font_scale: f32,
    card_height: f32,
) -> Option<DeckUiAction> {
    let mut action = None;
    let accent = match deck.id {
        DeckId::A => DECK_A,
        DeckId::B => DECK_B,
    };

    let shared = &deck.shared;
    let has_track = shared.has_track.load(Ordering::Acquire);
    let can_transport = (has_track || state.is_video_only) && !state.loading;
    let is_playing = if state.is_video_only {
        state.video_playing
    } else {
        shared.playing.load(Ordering::Acquire)
    };
    let is_fading_out = shared.fade_out_active.load(Ordering::Acquire);
    let total_frames = shared.total_frames.load(Ordering::Acquire);
    let pos_frames = shared.position_frames.load(Ordering::Acquire);
    let cue_frame = shared.cue_frame.load(Ordering::Acquire);
    let pos_secs = shared.position_secs();
    let dur_secs = shared.duration_secs();
    let rem_secs = shared.remaining_secs();
    let mut pfl = shared.pfl_cue.load(Ordering::Acquire);

    // Sync inline stage note draft whenever a new track is loaded
    let current_tid = state.track.as_ref().map(|t| t.id);
    if state.note_track_id != current_tid {
        state.note_track_id = current_tid;
        state.note_draft = state
            .track
            .as_ref()
            .map(|t| t.stage_note.clone())
            .unwrap_or_default();
    }

    let border_col = if is_playing { accent } else { BORDER_SUBTLE };
    let border_w = if is_playing { 1.5_f32 } else { 1.0_f32 };

    let frame_resp = Frame::new()
        .fill(BG_PANEL)
        .stroke(Stroke::new(border_w, border_col))
        .corner_radius(10.0)
        .inner_margin(Vec2::new(10.0, 8.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height((card_height - 16.0).max(204.0));

            // ROW 1: Status Pill + Title/Artist + Big Remaining Countdown
            ui.horizontal(|ui| {
                let status_label = match (deck.id, is_playing, has_track || state.is_video_only) {
                    (DeckId::A, true, _) => "DECK A • NO AR",
                    (DeckId::A, false, true) => "DECK A • PRONTO",
                    (DeckId::A, false, false) => "DECK A",
                    (DeckId::B, true, _) => "DECK B • NO AR",
                    (DeckId::B, false, true) => "DECK B • PRONTO",
                    (DeckId::B, false, false) => "DECK B",
                };
                draw_pill(
                    ui,
                    status_label,
                    if is_playing { DARK_TEXT_ON_ACCENT } else { accent },
                    if is_playing {
                        accent
                    } else {
                        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 26)
                    },
                    Some(accent),
                    scaled(11.0, font_scale),
                );

                if let Some(track) = &state.track {
                    if track.played_in_session {
                        draw_pill(
                            ui,
                            "✔ TOCADA HOJE",
                            KEY_LOCK_GREEN,
                            Color32::from_rgba_unmultiplied(16, 185, 129, 26),
                            Some(KEY_LOCK_GREEN),
                            scaled(10.0, font_scale),
                        );
                    } else if track.play_count > 0 {
                        draw_pill(
                            ui,
                            &format!("● USADA ({}x)", track.play_count),
                            WARN_AMBER,
                            Color32::from_rgba_unmultiplied(251, 191, 36, 24),
                            Some(WARN_AMBER),
                            scaled(10.0, font_scale),
                        );
                    } else {
                        draw_pill(
                            ui,
                            "○ NOVA",
                            TEXT_MUTED,
                            BG_ELEVATED,
                            Some(BORDER_SUBTLE),
                            scaled(10.0, font_scale),
                        );
                    }
                    if let Some(lufs) = track.lufs_integrated {
                        draw_pill(
                            ui,
                            &format!("{lufs:.1} LUFS"),
                            TEXT_SECONDARY,
                            BG_ELEVATED,
                            Some(BORDER_SUBTLE),
                            scaled(10.0, font_scale),
                        );
                    }
                    // Quick clickable quality stars on deck header
                    let tid = track.id;
                    let cur_q = track.quality_rating;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 1.0;
                        for star in 1..=5u8 {
                            let lit = star <= cur_q;
                            let star_col = if lit { WARN_AMBER } else { Color32::from_rgb(65, 74, 92) };
                            if ui
                                .add(
                                    Button::new(RichText::new("★").size(scaled(12.0, font_scale)).color(star_col))
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::NONE)
                                        .min_size(Vec2::new(14.0, 16.0)),
                                )
                                .on_hover_text(format!("Qualificar playback: {star}★ ({})", TrackRecord::quality_label(star)))
                                .clicked()
                            {
                                let next_q = if cur_q == star { 0 } else { star };
                                action = Some(DeckUiAction::SetTrackQuality {
                                    track_id: tid,
                                    rating: next_q,
                                });
                            }
                        }
                    });
                }

                // Right-aligned Big Digital Remaining Time Countdown
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let rem_col = if is_playing && rem_secs <= 15.0 {
                        WARN_RED
                    } else if is_playing && rem_secs <= 30.0 {
                        WARN_AMBER
                    } else if is_playing {
                        accent
                    } else {
                        TEXT_PRIMARY
                    };
                    let rem_text = if dur_secs > 0.0 {
                        format!("-{}", format_time(rem_secs))
                    } else {
                        "--:--".to_string()
                    };
                    ui.label(
                        RichText::new(rem_text)
                            .size(scaled(22.0, font_scale))
                            .strong()
                            .monospace()
                            .color(rem_col),
                    );
                    if dur_secs > 0.0 {
                        ui.label(
                            RichText::new(format!("{} / {}", format_time(pos_secs), format_time(dur_secs)))
                                .size(scaled(11.0, font_scale))
                                .monospace()
                                .color(TEXT_MUTED),
                        );
                    }
                });
            });

            // Track Title + Artist line
            ui.horizontal(|ui| {
                if state.loading {
                    ui.label(
                        RichText::new("Carregando playback...")
                            .size(scaled(14.5, font_scale))
                            .color(accent)
                            .italics(),
                    );
                } else if let Some(track) = &state.track {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&track.title)
                                .size(scaled(15.5, font_scale))
                                .strong()
                                .color(TEXT_PRIMARY),
                        )
                        .truncate(),
                    );
                    if !track.artist.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("— {}", track.artist))
                                    .size(scaled(12.5, font_scale))
                                    .color(TEXT_MUTED),
                            )
                            .truncate(),
                        );
                    }
                } else {
                    ui.label(
                        RichText::new("Duplo clique em um playback ou pasta para carregar")
                            .size(scaled(13.0, font_scale))
                            .color(TEXT_MUTED),
                    );
                }
            });

            ui.add_space(3.0);

            // ROW 2: Waveform (Amber on Deck A, Cyan on Deck B)
            let progress = if total_frames > 0 {
                (pos_frames as f64 / total_frames as f64).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            let cue_prog = if total_frames > 0 && cue_frame > 0 {
                Some((cue_frame as f64 / total_frames as f64) as f32)
            } else {
                None
            };
            let fade_zone = automix_trigger_secs.and_then(|trig| {
                if dur_secs > trig as f64 + 1.0 {
                    Some(((dur_secs - trig as f64) / dur_secs).clamp(0.0, 1.0) as f32)
                } else {
                    None
                }
            });
            let wf_h = scaled(46.0, font_scale);
            if let Some(seek_frac) = draw_waveform(
                ui,
                &state.waveform_peaks,
                progress,
                cue_prog,
                fade_zone,
                accent,
                wf_h,
            ) && has_track
            {
                let target_frame = ((seek_frac as f64) * (total_frames as f64)).round() as u64;
                deck.seek(target_frame);
                action = Some(DeckUiAction::Seeked(seek_frac as f64 * dur_secs));
            }

            ui.add_space(3.0);

            // ROW 3: Stage Note (Nota de Palco) — editable inline
            if let Some(track) = &state.track {
                let tid = track.id;
                let has_note = !state.note_draft.trim().is_empty();
                let note_border = if has_note { accent } else { BORDER_SUBTLE };
                Frame::new()
                    .fill(if has_note {
                        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 18)
                    } else {
                        BG_INPUT
                    })
                    .stroke(Stroke::new(1.0_f32, note_border))
                    .corner_radius(6.0)
                    .inner_margin(Vec2::new(6.0, 2.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("●")
                                    .size(scaled(10.0, font_scale))
                                    .color(if has_note { accent } else { TEXT_MUTED }),
                            );
                            let resp = ui.add(
                                TextEdit::singleline(&mut state.note_draft)
                                    .frame(false)
                                    .desired_width(ui.available_width() - 4.0)
                                    .font(egui::FontId::proportional(scaled(11.5, font_scale)))
                                    .text_color(if has_note { TEXT_PRIMARY } else { TEXT_MUTED })
                                    .hint_text("Nota de palco (ex.: Entra direto na voz, Contagem 4 tempos, Final seco)..."),
                            );
                            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if (resp.lost_focus() || enter)
                                && state.note_draft.trim() != track.stage_note.trim()
                            {
                                action = Some(DeckUiAction::SetTrackStageNote {
                                    track_id: tid,
                                    note: state.note_draft.clone(),
                                });
                            }
                        });
                    });
                ui.add_space(3.0);
            }

            // ROW 4: Prominent TOM / PITCH SHIFT + Slider + Formant + SALVAR TOM
            let mut pitch_st = shared.pitch_semitones();
            let mut formant_st = shared.formant_semitones();
            let mut formant_auto = shared.formant_auto.load(Ordering::Acquire);

            let saved_pitch = state.track.as_ref().and_then(|t| t.saved_pitch_semitones);
            let is_saved_match = saved_pitch
                .map(|sp| (sp - pitch_st).abs() < 0.05)
                .unwrap_or(false);

            Frame::new()
                .fill(BG_INPUT)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(7.0)
                .inner_margin(Vec2::new(7.0, 5.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let btn_h = scaled(24.0, font_scale);
                        ui.label(
                            RichText::new("TOM")
                                .size(scaled(11.0, font_scale))
                                .strong()
                                .color(accent),
                        );

                        // -1.0 st
                        if ui
                            .add(
                                Button::new(RichText::new("-1").size(scaled(11.0, font_scale)).strong())
                                    .fill(BG_ELEVATED)
                                    .min_size(Vec2::new(26.0, btn_h)),
                            )
                            .on_hover_text("Descer 1 semitom")
                            .clicked()
                        {
                            pitch_st = (pitch_st - 1.0).clamp(-12.0, 12.0);
                            if formant_auto {
                                formant_st = -pitch_st;
                            }
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        }

                        // -0.5 st
                        if ui
                            .add(
                                Button::new(RichText::new("-0.5").size(scaled(11.0, font_scale)))
                                    .fill(BG_ELEVATED)
                                    .min_size(Vec2::new(34.0, btn_h)),
                            )
                            .on_hover_text("Descer meio semitom")
                            .clicked()
                        {
                            pitch_st = (((pitch_st - 0.5) * 2.0).round() / 2.0).clamp(-12.0, 12.0);
                            if formant_auto {
                                formant_st = -pitch_st;
                            }
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        }

                        // Current Pitch readout (double-click resets to 0.0 st!)
                        let pitch_col = if pitch_st.abs() < 0.05 {
                            TEXT_PRIMARY
                        } else {
                            accent
                        };
                        let pitch_box = ui
                            .add(
                                Button::new(
                                    RichText::new(format!("{pitch_st:+.1} st"))
                                        .size(scaled(12.5, font_scale))
                                        .strong()
                                        .monospace()
                                        .color(pitch_col),
                                )
                                .fill(Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 20))
                                .stroke(Stroke::new(1.0_f32, if pitch_st.abs() >= 0.05 { accent } else { BORDER_SUBTLE }))
                                .min_size(Vec2::new(62.0, btn_h)),
                            )
                            .on_hover_text("Duplo clique para resetar o Tom para 0.0 st");
                        if pitch_box.double_clicked() {
                            pitch_st = 0.0;
                            if formant_auto {
                                formant_st = 0.0;
                            }
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        }

                        // +0.5 st
                        if ui
                            .add(
                                Button::new(RichText::new("+0.5").size(scaled(11.0, font_scale)))
                                    .fill(BG_ELEVATED)
                                    .min_size(Vec2::new(34.0, btn_h)),
                            )
                            .on_hover_text("Subir meio semitom")
                            .clicked()
                        {
                            pitch_st = (((pitch_st + 0.5) * 2.0).round() / 2.0).clamp(-12.0, 12.0);
                            if formant_auto {
                                formant_st = -pitch_st;
                            }
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        }

                        // +1.0 st
                        if ui
                            .add(
                                Button::new(RichText::new("+1").size(scaled(11.0, font_scale)).strong())
                                    .fill(BG_ELEVATED)
                                    .min_size(Vec2::new(26.0, btn_h)),
                            )
                            .on_hover_text("Subir 1 semitom")
                            .clicked()
                        {
                            pitch_st = (pitch_st + 1.0).clamp(-12.0, 12.0);
                            if formant_auto {
                                formant_st = -pitch_st;
                            }
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        }

                        // Horizontal Pitch Slider (double-click resets to 0.0!)
                        let slider_w = (ui.available_width() - 185.0).clamp(48.0, 160.0);
                        ui.spacing_mut().slider_width = slider_w;
                        let s_resp = ui
                            .add(
                                Slider::new(&mut pitch_st, -12.0..=12.0)
                                    .show_value(false)
                                    .step_by(0.5),
                            )
                            .on_hover_text("Ajuste de Tom (duplo clique = 0.0 st)");
                        if s_resp.double_clicked() {
                            pitch_st = 0.0;
                            if formant_auto {
                                formant_st = 0.0;
                            }
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        } else if s_resp.changed() {
                            if formant_auto {
                                formant_st = -pitch_st;
                            }
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        }

                        // Formant Auto toggle
                        let fmt_fill = if formant_auto {
                            Color32::from_rgba_unmultiplied(16, 185, 129, 34)
                        } else {
                            BG_ELEVATED
                        };
                        let fmt_fg = if formant_auto { KEY_LOCK_GREEN } else { TEXT_MUTED };
                        if ui
                            .add(
                                Button::new(
                                    RichText::new("FMT")
                                        .size(scaled(10.5, font_scale))
                                        .strong()
                                        .color(fmt_fg),
                                )
                                .fill(fmt_fill)
                                .stroke(Stroke::new(1.0_f32, if formant_auto { KEY_LOCK_GREEN } else { BORDER_SUBTLE }))
                                .min_size(Vec2::new(38.0, btn_h)),
                            )
                            .on_hover_text("Preservar timbre natural (Auto-Formant)")
                            .clicked()
                        {
                            formant_auto = !formant_auto;
                            formant_st = if formant_auto { -pitch_st } else { 0.0 };
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        }

                        // SALVAR TOM button
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if let Some(track) = &state.track {
                                let tid = track.id;
                                let (lbl, fill, fg) = if is_saved_match {
                                    ("✓ TOM SALVO", KEY_LOCK_GREEN, DARK_TEXT_ON_ACCENT)
                                } else {
                                    ("SALVAR TOM", accent, DARK_TEXT_ON_ACCENT)
                                };
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new(lbl)
                                                .size(scaled(11.0, font_scale))
                                                .strong()
                                                .color(fg),
                                        )
                                        .fill(fill)
                                        .min_size(Vec2::new(96.0, btn_h)),
                                    )
                                    .on_hover_text("Salvar esta tonalidade no banco para esta música")
                                    .clicked()
                                {
                                    action = Some(DeckUiAction::SaveTrackKey {
                                        track_id: tid,
                                        pitch_st,
                                        formant_st,
                                        formant_auto,
                                    });
                                }
                            }
                        });
                    });
                });

            ui.add_space(4.0);

            // ROW 5: Bold Tactile Transport (PLAY/PAUSE, FADE OUT 3s, STOP, CUE, FONE)
            ui.horizontal(|ui| {
                let btn_h = scaled(32.0, font_scale);

                // PLAY / PAUSE
                let play_text = if is_playing { "⏸ PAUSAR" } else { "▶ PLAY" };
                let play_fill = if is_playing {
                    accent
                } else {
                    Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 36)
                };
                let play_fg = if is_playing { DARK_TEXT_ON_ACCENT } else { accent };
                if ui
                    .add_enabled(
                        can_transport,
                        Button::new(
                            RichText::new(play_text)
                                .size(scaled(13.0, font_scale))
                                .strong()
                                .color(play_fg),
                        )
                        .fill(play_fill)
                        .stroke(Stroke::new(1.2_f32, accent))
                        .min_size(Vec2::new(scaled(104.0, font_scale), btn_h)),
                    )
                    .clicked()
                {
                    if state.is_video_only {
                        action = Some(DeckUiAction::VideoTogglePlay);
                    } else {
                        shared.cancel_fade_out();
                        deck.toggle_play();
                    }
                }

                // FADE OUT (3s)
                let fade_fill = if is_fading_out {
                    WARN_AMBER
                } else {
                    BG_ELEVATED
                };
                let fade_fg = if is_fading_out {
                    DARK_TEXT_ON_ACCENT
                } else {
                    TEXT_PRIMARY
                };
                if ui
                    .add_enabled(
                        has_track && is_playing && !state.is_video_only,
                        Button::new(
                            RichText::new(if is_fading_out { "↘ FADING..." } else { "↘ FADE OUT (3s)" })
                                .size(scaled(11.5, font_scale))
                                .strong()
                                .color(fade_fg),
                        )
                        .fill(fade_fill)
                        .stroke(Stroke::new(1.0_f32, if is_fading_out { WARN_AMBER } else { BORDER_SUBTLE }))
                        .min_size(Vec2::new(scaled(112.0, font_scale), btn_h)),
                    )
                    .on_hover_text("Abaixa o volume suavemente em 3 segundos e pausa (Atalho: Esc)")
                    .clicked()
                {
                    shared.trigger_fade_out();
                }

                // STOP
                if ui
                    .add_enabled(
                        can_transport,
                        Button::new(
                            RichText::new("■ STOP")
                                .size(scaled(11.5, font_scale))
                                .strong()
                                .color(WARN_RED),
                        )
                        .fill(Color32::from_rgba_unmultiplied(239, 68, 68, 22))
                        .stroke(Stroke::new(1.0_f32, WARN_RED))
                        .min_size(Vec2::new(scaled(68.0, font_scale), btn_h)),
                    )
                    .on_hover_text("Parar e voltar ao início (00:00)")
                    .clicked()
                {
                    shared.cancel_fade_out();
                    if state.is_video_only {
                        state.video_playing = false;
                    } else {
                        deck.pause();
                        deck.seek(0);
                    }
                    action = Some(DeckUiAction::Stopped);
                }

                // CUE + SET CUE
                if ui
                    .add_enabled(
                        has_track && !state.loading,
                        Button::new(RichText::new("CUE").size(scaled(11.5, font_scale)).strong())
                            .fill(BG_ELEVATED)
                            .min_size(Vec2::new(scaled(46.0, font_scale), btn_h)),
                    )
                    .on_hover_text("Voltar para o ponto CUE e pausar")
                    .clicked()
                {
                    shared.cancel_fade_out();
                    deck.jump_to_cue_and_pause();
                    let cue_secs = if total_frames > 0 {
                        (cue_frame as f64 / total_frames as f64) * dur_secs
                    } else {
                        0.0
                    };
                    action = Some(DeckUiAction::Seeked(cue_secs));
                }

                if ui
                    .add_enabled(
                        has_track && !state.loading,
                        Button::new(RichText::new("SET").size(scaled(11.0, font_scale)))
                            .fill(BG_ELEVATED)
                            .min_size(Vec2::new(scaled(40.0, font_scale), btn_h)),
                    )
                    .on_hover_text("Marcar ponto CUE aqui")
                    .clicked()
                {
                    deck.set_cue_here();
                }

                // PFL / FONE button right-aligned
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let pfl_fill = if pfl { DECK_B } else { BG_ELEVATED };
                    let pfl_fg = if pfl { DARK_TEXT_ON_ACCENT } else { TEXT_SECONDARY };
                    if ui
                        .add(
                            Button::new(
                                RichText::new("🎧 FONE")
                                    .size(scaled(11.5, font_scale))
                                    .strong()
                                    .color(pfl_fg),
                            )
                            .fill(pfl_fill)
                            .min_size(Vec2::new(scaled(74.0, font_scale), btn_h)),
                        )
                        .on_hover_text("Enviar este deck para a pré-escuta no fone")
                        .clicked()
                    {
                        pfl = !pfl;
                        shared.pfl_cue.store(pfl, Ordering::Release);
                    }
                });
            });
        });

    // Thin glowing top accent bar
    let top_rect = Rect::from_min_size(
        Pos2::new(frame_resp.response.rect.min.x + 8.0, frame_resp.response.rect.min.y),
        Vec2::new((frame_resp.response.rect.width() - 16.0).max(0.0), 2.5),
    );
    ui.painter().rect_filled(top_rect, 1.5, accent);

    action
}
