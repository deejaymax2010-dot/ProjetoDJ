use crate::audio::deck::{DeckHandle, DeckId};
use crate::library::db::TrackRecord;
use crate::ui::browser_view::{DragHoverTarget, DragTrackRef, DraggedTracksPayload};
use crate::ui::theme::{
    BG_ELEVATED, BG_INPUT, BG_PANEL, BORDER_SUBTLE, DARK_TEXT_ON_ACCENT, DECK_A, DECK_B,
    KEY_LOCK_GREEN, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WARN_AMBER, WARN_RED, draw_pill,
    draw_waveform, format_time_tenths, scaled, slider_reset_on_double_click,
};
use egui::{
    Align, Button, Color32, FontId, Frame, Layout, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::Instant;

pub struct DeckUiState {
    pub track: Option<TrackRecord>,
    pub waveform_peaks: Vec<u8>,
    pub tap_times: VecDeque<Instant>,
    pub pitch_range_pct: f32,
    pub loading: bool,
    pub is_video_only: bool,
    pub video_playing: bool,
    pub video_pos_secs: f64,
    pub video_dur_secs: f64,
    pub on_air_secs: f32,
    pub marked_played_this_load: bool,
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
            video_pos_secs: 0.0,
            video_dur_secs: 0.0,
            on_air_secs: 0.0,
            marked_played_this_load: false,
        }
    }
}

pub enum DeckUiAction {
    UpdateTrackBpm { track_id: i64, new_bpm: f64 },
    SyncToOtherDeck,
    Seeked(f64),
    VideoTogglePlay,
    Stopped,
    DropTrack(DragTrackRef),
}

#[allow(clippy::too_many_arguments)]
pub fn draw_deck_panel(
    ui: &mut Ui,
    deck: &DeckHandle,
    state: &mut DeckUiState,
    other_live_bpm: Option<f64>,
    automix_trigger_secs: Option<f32>,
    font_scale: f32,
    card_height: f32,
    allow_drop: bool,
    drag_hover_target: &mut DragHoverTarget,
) -> (Option<DeckUiAction>, Rect) {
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
    let key_lock = shared.key_lock.load(Ordering::Acquire);
    let tempo_ratio = shared.tempo_ratio();
    let total_frames = shared.total_frames.load(Ordering::Acquire);
    let pos_frames = shared.position_frames.load(Ordering::Acquire);
    let cue_frame = shared.cue_frame.load(Ordering::Acquire);
    let (pos_secs, dur_secs, rem_secs) = if state.is_video_only {
        let dur = if state.video_dur_secs > 0.0 {
            state.video_dur_secs
        } else {
            state.track.as_ref().map(|t| t.duration_secs).unwrap_or(0.0)
        };
        let pos = if dur > 0.0 {
            state.video_pos_secs.clamp(0.0, dur)
        } else {
            state.video_pos_secs.max(0.0)
        };
        (pos, dur, (dur - pos).max(0.0))
    } else {
        (
            shared.position_secs(),
            shared.duration_secs(),
            shared.remaining_secs(),
        )
    };
    let mut pfl = shared.pfl_cue.load(Ordering::Acquire);

    let border_col = if is_playing { accent } else { BORDER_SUBTLE };
    let border_w = if is_playing { 1.4_f32 } else { 1.0_f32 };

    let frame_resp = Frame::new()
        .fill(BG_PANEL)
        .stroke(Stroke::new(border_w, border_col))
        .corner_radius(10.0)
        .inner_margin(Vec2::new(10.0, 8.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height((card_height - 16.0).max(170.0));

            // Top bar: Deck pill + Played badge + Track Title
            ui.horizontal(|ui| {
                draw_pill(
                    ui,
                    deck.id.label(),
                    DARK_TEXT_ON_ACCENT,
                    accent,
                    None,
                    scaled(12.5, font_scale),
                );

                if state.loading {
                    ui.label(
                        RichText::new("Carregando faixa...")
                            .size(scaled(14.0, font_scale))
                            .color(accent)
                            .italics(),
                    );
                } else if let Some(track) = &state.track {
                    if track.played_in_session {
                        draw_pill(
                            ui,
                            "✔ TOCADA",
                            KEY_LOCK_GREEN,
                            Color32::from_rgba_unmultiplied(34, 229, 132, 30),
                            Some(KEY_LOCK_GREEN),
                            scaled(11.5, font_scale),
                        );
                    } else if track.play_count > 0 {
                        draw_pill(
                            ui,
                            "● ANTERIOR",
                            WARN_AMBER,
                            Color32::from_rgba_unmultiplied(255, 195, 48, 28),
                            Some(WARN_AMBER),
                            scaled(11.0, font_scale),
                        )
                        .on_hover_text(format!(
                            "Já tocada em evento anterior ({}×) — ainda não tocada hoje",
                            track.play_count
                        ));
                    }

                    let title_text = if track.artist.is_empty() {
                        track.title.clone()
                    } else {
                        format!("{} — {}", track.artist, track.title)
                    };
                    ui.add(
                        egui::Label::new(
                            RichText::new(title_text)
                                .strong()
                                .size(scaled(15.0, font_scale))
                                .color(TEXT_PRIMARY),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&track.path);
                } else {
                    ui.label(
                        RichText::new("Nenhuma faixa carregada")
                            .size(scaled(14.0, font_scale))
                            .color(TEXT_MUTED)
                            .italics(),
                    );
                }
            });

            ui.add_space(4.0);

            // Time + Compact 2-row BPM card
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.vertical(|ui| {
                    let rem_color = if is_playing && rem_secs > 0.0 && rem_secs < 15.0 {
                        WARN_RED
                    } else {
                        TEXT_PRIMARY
                    };
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        ui.label(
                            RichText::new(format_time_tenths(pos_secs))
                                .monospace()
                                .size(scaled(15.5, font_scale))
                                .strong()
                                .color(accent),
                        );
                        ui.label(
                            RichText::new("/")
                                .size(scaled(13.5, font_scale))
                                .color(TEXT_MUTED),
                        );
                        ui.label(
                            RichText::new(format!("-{}", format_time_tenths(rem_secs)))
                                .monospace()
                                .size(scaled(15.5, font_scale))
                                .strong()
                                .color(rem_color),
                        );
                    });
                    let total_txt = if dur_secs > 0.0 {
                        format!("Tot {}", format_time_tenths(dur_secs))
                    } else {
                        "Tot --:--.-".to_string()
                    };
                    let track_lufs = state.track.as_ref().and_then(|t| t.lufs_integrated);
                    let lufs_gain = shared.lufs_gain();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        ui.label(
                            RichText::new(total_txt)
                                .size(scaled(10.5, font_scale))
                                .color(TEXT_MUTED),
                        );
                        if let Some(lufs) = track_lufs {
                            let lufs_tip = if (lufs_gain - 1.0).abs() > 0.02 {
                                format!("LUFS integrado: {lufs:.1} (ajuste {:+.1} dB)", 20.0 * lufs_gain.log10())
                            } else {
                                format!("LUFS integrado: {lufs:.1}")
                            };
                            ui.label(
                                RichText::new(format!("• {lufs:.1}"))
                                    .size(scaled(10.5, font_scale))
                                    .monospace()
                                    .color(TEXT_MUTED),
                            )
                            .on_hover_text(lufs_tip);
                            if (lufs_gain - 1.0).abs() > 0.02 {
                                let db = 20.0 * lufs_gain.log10();
                                let db_col = if db > 0.0 { WARN_AMBER } else { KEY_LOCK_GREEN };
                                ui.label(
                                    RichText::new(format!("{db:+.1}dB"))
                                        .size(scaled(10.0, font_scale))
                                        .monospace()
                                        .color(db_col),
                                );
                            }
                        }
                    });
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let base_bpm = state.track.as_ref().and_then(|t| t.bpm);
                    let live_bpm = base_bpm.map(|b| b * tempo_ratio as f64);

                    Frame::new()
                        .fill(BG_INPUT)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .corner_radius(8.0)
                        .inner_margin(Vec2::new(6.0, 3.0))
                        .show(ui, |ui| {
                            ui.spacing_mut().button_padding = Vec2::new(5.0, 2.0);
                            ui.spacing_mut().item_spacing.x = 3.0;
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    let bpm_str = live_bpm
                                        .map(|b| format!("{b:.1} BPM"))
                                        .unwrap_or_else(|| "---.- BPM".to_string());
                                    ui.label(
                                        RichText::new(bpm_str)
                                            .monospace()
                                            .size(scaled(14.5, font_scale))
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    let orig_str = base_bpm
                                        .map(|b| format!("({b:.1})"))
                                        .unwrap_or_else(|| "—".to_string());
                                    ui.label(
                                        RichText::new(orig_str)
                                            .size(scaled(10.5, font_scale))
                                            .color(TEXT_MUTED),
                                    )
                                    .on_hover_text("BPM original da faixa");
                                });

                                ui.horizontal(|ui| {
                                    let btn_h = scaled(20.0, font_scale);
                                    let can_sync = base_bpm.is_some() && other_live_bpm.is_some();
                                    if ui
                                        .add_enabled(
                                            can_sync,
                                            Button::new(
                                                RichText::new("SYNC")
                                                    .size(scaled(11.0, font_scale))
                                                    .strong()
                                                    .color(if can_sync {
                                                        Color32::WHITE
                                                    } else {
                                                        TEXT_MUTED
                                                    }),
                                            )
                                            .fill(if can_sync {
                                                Color32::from_rgb(32, 74, 102)
                                            } else {
                                                BG_ELEVATED
                                            })
                                            .min_size(Vec2::new(scaled(40.0, font_scale), btn_h)),
                                        )
                                        .on_hover_text(
                                            "Igualar BPM ao outro deck mantendo o timbre (Key Lock)",
                                        )
                                        .clicked()
                                    {
                                        action = Some(DeckUiAction::SyncToOtherDeck);
                                    }

                                    if ui
                                        .add_enabled(
                                            state.track.is_some(),
                                            Button::new(
                                                RichText::new("TAP")
                                                    .size(scaled(11.0, font_scale)),
                                            )
                                            .min_size(Vec2::new(scaled(34.0, font_scale), btn_h)),
                                        )
                                        .on_hover_text(
                                            "Clique no ritmo da batida (3+ toques) para definir o BPM",
                                        )
                                        .clicked()
                                    {
                                        let now = Instant::now();
                                        if let Some(last) = state.tap_times.back()
                                            && now.duration_since(*last).as_secs_f64() > 2.5
                                        {
                                            state.tap_times.clear();
                                        }
                                        state.tap_times.push_back(now);
                                        while state.tap_times.len() > 6 {
                                            state.tap_times.pop_front();
                                        }
                                        if state.tap_times.len() >= 3 {
                                            let mut sum = 0.0;
                                            for w in state
                                                .tap_times
                                                .iter()
                                                .zip(state.tap_times.iter().skip(1))
                                            {
                                                sum += w.1.duration_since(*w.0).as_secs_f64();
                                            }
                                            let avg_interval =
                                                sum / (state.tap_times.len() - 1) as f64;
                                            if avg_interval > 0.2 {
                                                let raw_bpm =
                                                    (60.0 / avg_interval) / tempo_ratio as f64;
                                                if let Some(track) = &state.track {
                                                    let clamped =
                                                        (raw_bpm.clamp(40.0, 260.0) * 10.0).round()
                                                            / 10.0;
                                                    action = Some(DeckUiAction::UpdateTrackBpm {
                                                        track_id: track.id,
                                                        new_bpm: clamped,
                                                    });
                                                }
                                            }
                                        }
                                    }

                                    if let (Some(track), Some(bpm_val)) = (&state.track, base_bpm) {
                                        if ui
                                            .add(
                                                Button::new(
                                                    RichText::new("÷2")
                                                        .size(scaled(11.5, font_scale)),
                                                )
                                                .min_size(Vec2::new(28.0, btn_h)),
                                            )
                                            .on_hover_text("Dividir BPM base por 2")
                                            .clicked()
                                        {
                                            let halved = (bpm_val * 0.5).clamp(40.0, 260.0);
                                            action = Some(DeckUiAction::UpdateTrackBpm {
                                                track_id: track.id,
                                                new_bpm: (halved * 10.0).round() / 10.0,
                                            });
                                        }
                                        if ui
                                            .add(
                                                Button::new(
                                                    RichText::new("×2")
                                                        .size(scaled(11.5, font_scale)),
                                                )
                                                .min_size(Vec2::new(28.0, btn_h)),
                                            )
                                            .on_hover_text("Dobrar BPM base")
                                            .clicked()
                                        {
                                            let doubled = (bpm_val * 2.0).clamp(40.0, 260.0);
                                            action = Some(DeckUiAction::UpdateTrackBpm {
                                                track_id: track.id,
                                                new_bpm: (doubled * 10.0).round() / 10.0,
                                            });
                                        }
                                    }
                                });
                            });
                        });
                });
            });

            ui.add_space(4.0);

            // Interactive Waveform (compact)
            let progress = if state.is_video_only {
                if dur_secs > 0.0 {
                    (pos_secs / dur_secs).clamp(0.0, 1.0) as f32
                } else {
                    0.0
                }
            } else if total_frames > 0 {
                (pos_frames as f64 / total_frames as f64).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            let cue_prog = if !state.is_video_only && total_frames > 0 && cue_frame > 0 {
                Some((cue_frame as f64 / total_frames as f64) as f32)
            } else {
                None
            };
            let fade_zone = automix_trigger_secs.and_then(|trig| {
                if dur_secs > 1.0 {
                    Some((1.0 - (trig as f64 / dur_secs) as f32).clamp(0.0, 1.0))
                } else {
                    None
                }
            });

            let peaks = if !state.waveform_peaks.is_empty() {
                state.waveform_peaks.as_slice()
            } else if let Some(t) = &state.track {
                t.waveform_peaks.as_slice()
            } else {
                &[]
            };

            if let Some(seek_frac) = draw_waveform(
                ui,
                peaks,
                progress,
                cue_prog,
                fade_zone,
                accent,
                scaled(46.0, font_scale),
            ) {
                if !state.loading {
                    if state.is_video_only && dur_secs > 0.0 {
                        let target_secs = (seek_frac as f64 * dur_secs).clamp(0.0, dur_secs);
                        state.video_pos_secs = target_secs;
                        action = Some(DeckUiAction::Seeked(target_secs));
                    } else if has_track && total_frames > 0 {
                        let target = (seek_frac as f64 * total_frames as f64).round() as u64;
                        deck.seek(target);
                        action = Some(DeckUiAction::Seeked(seek_frac as f64 * dur_secs));
                    }
                }
            }

            ui.add_space(4.0);

            // Transport row
            let btn_h = scaled(28.0, font_scale);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.spacing_mut().button_padding = Vec2::new(6.0, 3.0);
                let play_label = if is_playing { "⏸ PAUSA" } else { "▶ PLAY" };
                let play_fill = if is_playing { accent } else { BG_ELEVATED };
                let play_text_col = if is_playing {
                    DARK_TEXT_ON_ACCENT
                } else {
                    TEXT_PRIMARY
                };

                if ui
                    .add_enabled(
                        can_transport,
                        Button::new(
                            RichText::new(play_label)
                                .size(scaled(12.5, font_scale))
                                .strong()
                                .color(play_text_col),
                        )
                        .fill(play_fill)
                        .min_size(Vec2::new(scaled(74.0, font_scale), btn_h)),
                    )
                    .clicked()
                {
                    if state.is_video_only {
                        state.video_playing = !state.video_playing;
                        action = Some(DeckUiAction::VideoTogglePlay);
                    } else {
                        deck.toggle_play();
                    }
                }

                if ui
                    .add_enabled(
                        can_transport,
                        Button::new(
                            RichText::new("⏹ STOP")
                                .size(scaled(12.0, font_scale))
                                .strong(),
                        )
                        .min_size(Vec2::new(scaled(60.0, font_scale), btn_h)),
                    )
                    .on_hover_text("Para a reprodução e volta para o início (00:00)")
                    .clicked()
                {
                    if state.is_video_only {
                        state.video_playing = false;
                        state.video_pos_secs = 0.0;
                    } else {
                        deck.pause();
                        deck.seek(0);
                    }
                    action = Some(DeckUiAction::Stopped);
                }

                if ui
                    .add_enabled(
                        can_transport,
                        Button::new(RichText::new("CUE").size(scaled(12.0, font_scale)).strong())
                            .min_size(Vec2::new(scaled(44.0, font_scale), btn_h)),
                    )
                    .on_hover_text("Volta para o ponto CUE e pausa")
                    .clicked()
                {
                    if state.is_video_only {
                        state.video_playing = false;
                        state.video_pos_secs = 0.0;
                        action = Some(DeckUiAction::Stopped);
                    } else {
                        deck.jump_to_cue_and_pause();
                        let cue_secs = if total_frames > 0 {
                            (cue_frame as f64 / total_frames as f64) * dur_secs
                        } else {
                            0.0
                        };
                        action = Some(DeckUiAction::Seeked(cue_secs));
                    }
                }

                if ui
                    .add_enabled(
                        has_track,
                        Button::new(RichText::new("SET").size(scaled(11.5, font_scale)))
                            .min_size(Vec2::new(scaled(42.0, font_scale), btn_h)),
                    )
                    .on_hover_text("Marca o ponto CUE na posição atual (SET CUE)")
                    .clicked()
                {
                    deck.set_cue_here();
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let pfl_fill = if pfl { accent } else { BG_ELEVATED };
                    let pfl_text = if pfl {
                        DARK_TEXT_ON_ACCENT
                    } else {
                        TEXT_PRIMARY
                    };
                    let pfl_label = if pfl { "🎧 FONE" } else { "○ FONE" };
                    if ui
                        .add(
                            Button::new(
                                RichText::new(pfl_label)
                                    .size(scaled(11.5, font_scale))
                                    .strong()
                                    .color(pfl_text),
                            )
                            .fill(pfl_fill)
                            .min_size(Vec2::new(scaled(66.0, font_scale), btn_h)),
                        )
                        .on_hover_text("Pré-escuta no fone de ouvido (PFL)")
                        .clicked()
                    {
                        pfl = !pfl;
                        shared.pfl_cue.store(pfl, Ordering::Release);
                    }
                });
            });

            ui.add_space(4.0);

            // Single-row Pitch & Key Lock card
            Frame::new()
                .fill(BG_INPUT)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(8.0)
                .inner_margin(Vec2::new(8.0, 4.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let kl_fill = if key_lock {
                            KEY_LOCK_GREEN
                        } else {
                            BG_ELEVATED
                        };
                        let kl_text_col = if key_lock {
                            DARK_TEXT_ON_ACCENT
                        } else {
                            TEXT_SECONDARY
                        };
                        let kl_label = if key_lock { "🔒 KEY LOCK" } else { "🔓 VINIL" };
                        let kl_tip = if key_lock {
                            "Key Lock ligado: mantém o tom/timbre original mesmo alterando o BPM/velocidade"
                        } else {
                            "Modo Vinil: velocidade e tom mudam juntos como num toca-discos"
                        };
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(kl_label)
                                        .size(scaled(12.5, font_scale))
                                        .strong()
                                        .color(kl_text_col),
                                )
                                .fill(kl_fill)
                                .min_size(Vec2::new(0.0, scaled(22.0, font_scale))),
                            )
                            .on_hover_text(kl_tip)
                            .clicked()
                        {
                            deck.set_tempo(tempo_ratio, !key_lock);
                        }

                        let max_delta = state.pitch_range_pct / 100.0;
                        let min_r = (1.0 - max_delta).max(0.5);
                        let max_r = (1.0 + max_delta).min(2.0);
                        let mut slider_ratio = tempo_ratio.clamp(min_r, max_r);
                        let slider_w =
                            (ui.available_width() - scaled(138.0, font_scale)).max(56.0);
                        ui.spacing_mut().slider_width = slider_w;
                        ui.spacing_mut().button_padding = Vec2::new(5.0, 2.0);
                        let resp = ui
                            .add(
                                egui::Slider::new(&mut slider_ratio, min_r..=max_r)
                                    .show_value(false)
                                    .step_by(0.001),
                            )
                            .on_hover_text("Ajustar Pitch / Velocidade (duplo clique = 0%)");
                        if slider_reset_on_double_click(ui, &resp, &mut slider_ratio, 1.0) {
                            deck.set_tempo(slider_ratio, key_lock);
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            ui.spacing_mut().button_padding = Vec2::new(5.0, 2.0);
                            if ui
                                .add(
                                    Button::new(RichText::new("0%").size(scaled(11.0, font_scale)))
                                        .min_size(Vec2::new(scaled(28.0, font_scale), scaled(22.0, font_scale))),
                                )
                                .on_hover_text("Resetar pitch para velocidade original")
                                .clicked()
                            {
                                deck.set_tempo(1.0, key_lock);
                            }

                            let pct = (tempo_ratio - 1.0) * 100.0;
                            if ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(format!("{pct:+.1}%"))
                                            .monospace()
                                            .size(scaled(11.5, font_scale))
                                            .strong()
                                            .color(if pct.abs() < 0.05 { TEXT_MUTED } else { accent }),
                                    )
                                    .sense(Sense::click()),
                                )
                                .on_hover_text("Duplo clique para resetar Pitch para 0.0%")
                                .double_clicked()
                            {
                                deck.set_tempo(1.0, key_lock);
                            }

                            let range_btn = format!("±{}%", state.pitch_range_pct as i32);
                            if ui
                                .add(
                                    Button::new(
                                        RichText::new(range_btn).size(scaled(11.0, font_scale)),
                                    )
                                    .min_size(Vec2::new(scaled(38.0, font_scale), scaled(22.0, font_scale))),
                                )
                                .on_hover_text("Alternar alcance do Pitch (±8%, ±16%, ±50%)")
                                .clicked()
                            {
                                state.pitch_range_pct = match state.pitch_range_pct as i32 {
                                    8 => 16.0,
                                    16 => 50.0,
                                    _ => 8.0,
                                };
                            }
                        });
                    });

                    ui.add_space(3.0);

                    // Second row: TOM (Pitch Shift in semitones) + FMT (Formant Shift, ReaPitch style)
                    let mut pitch_st = shared.pitch_semitones();
                    let mut formant_st = shared.formant_semitones();
                    let mut formant_auto = shared.formant_auto.load(Ordering::Acquire);
                    let row_btn_h = scaled(20.0, font_scale);

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        ui.spacing_mut().button_padding = Vec2::new(4.0, 2.0);
                        ui.label(
                            RichText::new("TOM")
                                .size(scaled(10.5, font_scale))
                                .strong()
                                .color(TEXT_MUTED),
                        );

                        if ui
                            .add(
                                Button::new(RichText::new("-").size(scaled(11.5, font_scale)).strong())
                                    .min_size(Vec2::new(scaled(20.0, font_scale), row_btn_h)),
                            )
                            .on_hover_text("Descer 1 semitom")
                            .clicked()
                        {
                            pitch_st = (pitch_st - 1.0).clamp(-6.0, 6.0);
                            if formant_auto {
                                formant_st = -pitch_st;
                            }
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        }

                        if ui
                            .add(
                                egui::Label::new(
                                    RichText::new(format!("{pitch_st:+.1}st"))
                                        .monospace()
                                        .size(scaled(11.0, font_scale))
                                        .strong()
                                        .color(if pitch_st.abs() < 0.05 {
                                            TEXT_MUTED
                                        } else {
                                            accent
                                        }),
                                )
                                .sense(Sense::click()),
                            )
                            .on_hover_text("Duplo clique para resetar Tom para 0.0st")
                            .double_clicked()
                        {
                            pitch_st = 0.0;
                            if formant_auto {
                                formant_st = 0.0;
                            }
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        }

                        if ui
                            .add(
                                Button::new(RichText::new("+").size(scaled(11.5, font_scale)).strong())
                                    .min_size(Vec2::new(scaled(20.0, font_scale), row_btn_h)),
                            )
                            .on_hover_text("Subir 1 semitom")
                            .clicked()
                        {
                            pitch_st = (pitch_st + 1.0).clamp(-6.0, 6.0);
                            if formant_auto {
                                formant_st = -pitch_st;
                            }
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        }

                        ui.separator();

                        ui.label(
                            RichText::new("FMT")
                                .size(scaled(10.5, font_scale))
                                .strong()
                                .color(TEXT_MUTED),
                        )
                        .on_hover_text("Formant Shift (preserva o timbre da voz)");

                        if ui
                            .add(
                                Button::new(RichText::new("-").size(scaled(11.5, font_scale)).strong())
                                    .min_size(Vec2::new(scaled(20.0, font_scale), row_btn_h)),
                            )
                            .on_hover_text("Baixar Formant Shift (-0.5 semitom)")
                            .clicked()
                        {
                            formant_auto = false;
                            formant_st = ((formant_st - 0.5) * 2.0).round() / 2.0;
                            formant_st = formant_st.clamp(-6.0, 6.0);
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        }

                        if ui
                            .add(
                                egui::Label::new(
                                    RichText::new(format!("{formant_st:+.1}st"))
                                        .monospace()
                                        .size(scaled(11.0, font_scale))
                                        .strong()
                                        .color(if formant_st.abs() < 0.05 {
                                            TEXT_MUTED
                                        } else {
                                            KEY_LOCK_GREEN
                                        }),
                                )
                                .sense(Sense::click()),
                            )
                            .on_hover_text("Duplo clique para resetar Formant Shift para 0.0st")
                            .double_clicked()
                        {
                            formant_auto = false;
                            formant_st = 0.0;
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        }

                        if ui
                            .add(
                                Button::new(RichText::new("+").size(scaled(11.5, font_scale)).strong())
                                    .min_size(Vec2::new(scaled(20.0, font_scale), row_btn_h)),
                            )
                            .on_hover_text("Subir Formant Shift (+0.5 semitom)")
                            .clicked()
                        {
                            formant_auto = false;
                            formant_st = ((formant_st + 0.5) * 2.0).round() / 2.0;
                            formant_st = formant_st.clamp(-6.0, 6.0);
                            deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            ui.spacing_mut().button_padding = Vec2::new(4.0, 2.0);
                            if ui
                                .add(
                                    Button::new(RichText::new("0").size(scaled(10.5, font_scale)))
                                        .min_size(Vec2::new(scaled(20.0, font_scale), row_btn_h)),
                                )
                                .on_hover_text("Resetar Tom e Formant Shift para 0.0")
                                .clicked()
                            {
                                deck.set_pitch_formant(0.0, 0.0, formant_auto);
                            }

                            let auto_fill = if formant_auto {
                                KEY_LOCK_GREEN
                            } else {
                                BG_ELEVATED
                            };
                            let auto_fg = if formant_auto {
                                DARK_TEXT_ON_ACCENT
                            } else {
                                TEXT_MUTED
                            };
                            if ui
                                .add(
                                    Button::new(
                                        RichText::new("AUTO")
                                            .size(scaled(10.0, font_scale))
                                            .strong()
                                            .color(auto_fg),
                                    )
                                    .fill(auto_fill)
                                    .min_size(Vec2::new(scaled(38.0, font_scale), row_btn_h)),
                                )
                                .on_hover_text(
                                    "Preservar Formantes automaticamente: ao subir +2st no Tom, compensa -2st no Formant",
                                )
                                .clicked()
                            {
                                formant_auto = !formant_auto;
                                if formant_auto {
                                    formant_st = -pitch_st;
                                }
                                deck.set_pitch_formant(pitch_st, formant_st, formant_auto);
                            }
                        });
                    });
                });
        });

    let card_rect = frame_resp.response.rect;
    let stripe_col = if is_playing {
        accent
    } else {
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 120)
    };
    ui.painter().rect_filled(
        Rect::from_min_max(
            Pos2::new(card_rect.min.x + 12.0, card_rect.min.y + 1.0),
            Pos2::new(card_rect.max.x - 12.0, card_rect.min.y + 4.0),
        ),
        1.5,
        stripe_col,
    );

    let dragging = allow_drop && egui::DragAndDrop::has_payload_of_type::<DraggedTracksPayload>(ui.ctx());
    let os_files_hovered = allow_drop && ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
    if dragging || os_files_hovered {
        let hovered_for_drop = ui
            .ctx()
            .input(|i| i.pointer.latest_pos())
            .is_some_and(|p| card_rect.contains(p));
        let drop_col = if is_playing { WARN_RED } else { accent };

        if !hovered_for_drop {
            ui.painter().rect_stroke(
                card_rect,
                10.0,
                Stroke::new(
                    1.5_f32,
                    Color32::from_rgba_unmultiplied(
                        drop_col.r(),
                        drop_col.g(),
                        drop_col.b(),
                        if is_playing { 110 } else { 140 },
                    ),
                ),
                StrokeKind::Inside,
            );
        } else {
            if dragging {
                *drag_hover_target = DragHoverTarget::Deck {
                    deck: deck.id,
                    is_playing,
                };
            }
            ui.painter().rect_filled(
                card_rect,
                10.0,
                Color32::from_rgba_unmultiplied(drop_col.r(), drop_col.g(), drop_col.b(), 38),
            );
            ui.painter().rect_stroke(
                card_rect,
                10.0,
                Stroke::new(2.5_f32, drop_col),
                StrokeKind::Inside,
            );

            let msg = if is_playing {
                format!(
                    "⚠ {} TOCANDO — Solte para confirmar substituição",
                    deck.id.label()
                )
            } else {
                format!("▶ Solte para carregar no {}", deck.id.label())
            };
            let fg = if is_playing { WARN_RED } else { Color32::WHITE };
            let galley = ui.painter().layout_no_wrap(
                msg,
                FontId::proportional(scaled(14.0, font_scale)),
                fg,
            );
            let pill_rect =
                Rect::from_center_size(card_rect.center(), galley.size() + Vec2::new(26.0, 14.0));
            ui.painter().rect_filled(
                pill_rect,
                8.0,
                Color32::from_rgba_unmultiplied(15, 15, 18, 232),
            );
            ui.painter().rect_stroke(
                pill_rect,
                8.0,
                Stroke::new(1.5_f32, drop_col),
                StrokeKind::Inside,
            );
            let text_pos = pill_rect.center() - galley.size() * 0.5;
            ui.painter().galley(text_pos, galley, fg);

            if dragging && ui.ctx().input(|i| i.pointer.primary_released())
                && let Some(payload) =
                    egui::DragAndDrop::take_payload::<DraggedTracksPayload>(ui.ctx())
                && let Some(first) = payload.items.first()
            {
                action = Some(DeckUiAction::DropTrack(first.clone()));
            }
        }
    }

    (action, card_rect)
}
