use crate::audio::deck::{DeckHandle, DeckId};
use crate::library::db::TrackRecord;
use crate::ui::theme::{
    BG_ELEVATED, BG_PANEL, BORDER_SUBTLE, DECK_A, DECK_B, KEY_LOCK_GREEN, TEXT_MUTED,
    TEXT_PRIMARY, WARN_RED, draw_waveform, format_time_tenths,
};
use egui::{Align, Button, Color32, Frame, Layout, RichText, Stroke, Ui, Vec2};
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::Instant;

pub struct DeckUiState {
    pub track: Option<TrackRecord>,
    pub waveform_peaks: Vec<u8>,
    pub tap_times: VecDeque<Instant>,
    pub pitch_range_pct: f32,
    pub loading: bool,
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
            on_air_secs: 0.0,
            marked_played_this_load: false,
        }
    }
}

pub enum DeckUiAction {
    UpdateTrackBpm { track_id: i64, new_bpm: f64 },
    SyncToOtherDeck,
}

pub fn draw_deck_panel(
    ui: &mut Ui,
    deck: &DeckHandle,
    state: &mut DeckUiState,
    other_live_bpm: Option<f64>,
    automix_trigger_secs: Option<f32>,
) -> Option<DeckUiAction> {
    let mut action = None;
    let accent = match deck.id {
        DeckId::A => DECK_A,
        DeckId::B => DECK_B,
    };

    let shared = &deck.shared;
    let is_playing = shared.playing.load(Ordering::Acquire);
    let has_track = shared.has_track.load(Ordering::Acquire);
    let key_lock = shared.key_lock.load(Ordering::Acquire);
    let tempo_ratio = shared.tempo_ratio();
    let total_frames = shared.total_frames.load(Ordering::Acquire);
    let pos_frames = shared.position_frames.load(Ordering::Acquire);
    let cue_frame = shared.cue_frame.load(Ordering::Acquire);
    let pos_secs = shared.position_secs();
    let dur_secs = shared.duration_secs();
    let rem_secs = shared.remaining_secs();
    let mut pfl = shared.pfl_cue.load(Ordering::Acquire);

    Frame::new()
        .fill(BG_PANEL)
        .stroke(Stroke::new(1.0_f32, if is_playing { accent } else { BORDER_SUBTLE }))
        .corner_radius(6.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            // Top bar: Deck badge + Title/Artist + Time
            ui.horizontal(|ui| {
                Frame::new()
                    .fill(accent)
                    .corner_radius(4.0)
                    .inner_margin(Vec2::new(7.0, 2.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(deck.id.label())
                                .strong()
                                .color(Color32::from_rgb(12, 15, 20)),
                        );
                    });

                if state.loading {
                    ui.label(RichText::new("Carregando...").color(accent).italics());
                } else if let Some(track) = &state.track {
                    if track.played_in_session {
                        Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(46, 204, 113, 35))
                            .stroke(Stroke::new(1.0_f32, KEY_LOCK_GREEN))
                            .corner_radius(4.0)
                            .inner_margin(Vec2::new(5.0, 1.0))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("✓ TOCADA")
                                        .small()
                                        .strong()
                                        .color(KEY_LOCK_GREEN),
                                );
                            });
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
                                .size(14.0)
                                .color(TEXT_PRIMARY),
                        )
                        .truncate(),
                    );
                } else {
                    ui.label(
                        RichText::new("Nenhuma faixa carregada")
                            .color(TEXT_MUTED)
                            .italics(),
                    );
                }
            });

            ui.add_space(4.0);

            // Time + BPM readout row
            ui.horizontal(|ui| {
                // Time block
                ui.vertical(|ui| {
                    let rem_color = if is_playing && rem_secs > 0.0 && rem_secs < 15.0 {
                        WARN_RED
                    } else {
                        TEXT_PRIMARY
                    };
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format_time_tenths(pos_secs))
                                .monospace()
                                .size(16.0)
                                .strong()
                                .color(accent),
                        );
                        ui.label(RichText::new("/").color(TEXT_MUTED));
                        ui.label(
                            RichText::new(format!("-{}", format_time_tenths(rem_secs)))
                                .monospace()
                                .size(16.0)
                                .strong()
                                .color(rem_color),
                        );
                    });
                    if dur_secs > 0.0 {
                        ui.label(
                            RichText::new(format!("Total: {}", format_time_tenths(dur_secs)))
                                .small()
                                .color(TEXT_MUTED),
                        );
                    }
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let base_bpm = state.track.as_ref().and_then(|t| t.bpm);
                    let live_bpm = base_bpm.map(|b| b * tempo_ratio as f64);

                    // ÷2 / ×2 / TAP / SYNC controls
                    if let (Some(track), Some(bpm_val)) = (&state.track, base_bpm) {
                        if ui
                            .add(Button::new(RichText::new("×2").small()).min_size(Vec2::new(28.0, 22.0)))
                            .on_hover_text("Dobrar BPM base")
                            .clicked()
                        {
                            let doubled = (bpm_val * 2.0).clamp(40.0, 260.0);
                            action = Some(DeckUiAction::UpdateTrackBpm {
                                track_id: track.id,
                                new_bpm: (doubled * 10.0).round() / 10.0,
                            });
                        }
                        if ui
                            .add(Button::new(RichText::new("÷2").small()).min_size(Vec2::new(28.0, 22.0)))
                            .on_hover_text("Dividir BPM base por 2")
                            .clicked()
                        {
                            let halved = (bpm_val * 0.5).clamp(40.0, 260.0);
                            action = Some(DeckUiAction::UpdateTrackBpm {
                                track_id: track.id,
                                new_bpm: (halved * 10.0).round() / 10.0,
                            });
                        }
                    }

                    if ui
                        .add_enabled(
                            state.track.is_some(),
                            Button::new(RichText::new("TAP").small()).min_size(Vec2::new(36.0, 22.0)),
                        )
                        .on_hover_text("Clique no ritmo da batida (4+ toques) para definir o BPM")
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
                            for w in state.tap_times.iter().zip(state.tap_times.iter().skip(1)) {
                                sum += w.1.duration_since(*w.0).as_secs_f64();
                            }
                            let avg_interval = sum / (state.tap_times.len() - 1) as f64;
                            if avg_interval > 0.2 {
                                let raw_bpm = (60.0 / avg_interval) / tempo_ratio as f64;
                                if let Some(track) = &state.track {
                                    let clamped = (raw_bpm.clamp(40.0, 260.0) * 10.0).round() / 10.0;
                                    action = Some(DeckUiAction::UpdateTrackBpm {
                                        track_id: track.id,
                                        new_bpm: clamped,
                                    });
                                }
                            }
                        }
                    }

                    let can_sync = base_bpm.is_some() && other_live_bpm.is_some();
                    if ui
                        .add_enabled(
                            can_sync,
                            Button::new(RichText::new("SYNC").small().strong())
                                .fill(if can_sync { Color32::from_rgb(44, 62, 80) } else { BG_ELEVATED })
                                .min_size(Vec2::new(44.0, 22.0)),
                        )
                        .on_hover_text("Igualar BPM ao outro deck mantendo o timbre (Key Lock)")
                        .clicked()
                    {
                        action = Some(DeckUiAction::SyncToOtherDeck);
                    }

                    // BPM Display box
                    Frame::new()
                        .fill(BG_ELEVATED)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .corner_radius(4.0)
                        .inner_margin(Vec2::new(8.0, 3.0))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                let bpm_str = live_bpm
                                    .map(|b| format!("{b:.1} BPM"))
                                    .unwrap_or_else(|| "---.- BPM".to_string());
                                ui.label(
                                    RichText::new(bpm_str)
                                        .monospace()
                                        .size(16.0)
                                        .strong()
                                        .color(TEXT_PRIMARY),
                                );
                                let orig_str = base_bpm
                                    .map(|b| format!("Orig: {b:.1}"))
                                    .unwrap_or_else(|| "Sem BPM".to_string());
                                ui.label(RichText::new(orig_str).small().color(TEXT_MUTED));
                            });
                        });
                });
            });

            ui.add_space(4.0);

            // Interactive Waveform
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

            if let Some(seek_frac) =
                draw_waveform(ui, peaks, progress, cue_prog, fade_zone, accent, 52.0)
                && has_track
                && total_frames > 0
            {
                let target = (seek_frac as f64 * total_frames as f64).round() as u64;
                deck.seek(target);
            }

            ui.add_space(6.0);

            // Transport row
            ui.horizontal(|ui| {
                let play_label = if is_playing { "⏸ PAUSA" } else { "▶ PLAY" };
                let play_fill = if is_playing {
                    accent
                } else {
                    Color32::from_rgb(42, 49, 60)
                };
                let play_text_col = if is_playing {
                    Color32::from_rgb(12, 15, 20)
                } else {
                    TEXT_PRIMARY
                };

                if ui
                    .add_enabled(
                        has_track,
                        Button::new(RichText::new(play_label).strong().color(play_text_col))
                            .fill(play_fill)
                            .min_size(Vec2::new(86.0, 30.0)),
                    )
                    .clicked()
                {
                    deck.toggle_play();
                }

                if ui
                    .add_enabled(
                        has_track,
                        Button::new(RichText::new("CUE").strong())
                            .min_size(Vec2::new(56.0, 30.0)),
                    )
                    .on_hover_text("Volta para o ponto CUE e pausa")
                    .clicked()
                {
                    deck.jump_to_cue_and_pause();
                }

                if ui
                    .add_enabled(
                        has_track,
                        Button::new(RichText::new("SET CUE").small())
                            .min_size(Vec2::new(64.0, 30.0)),
                    )
                    .on_hover_text("Marca o ponto CUE na posição atual")
                    .clicked()
                {
                    deck.set_cue_here();
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let pfl_fill = if pfl {
                        accent
                    } else {
                        BG_ELEVATED
                    };
                    let pfl_text = if pfl {
                        Color32::from_rgb(12, 15, 20)
                    } else {
                        TEXT_PRIMARY
                    };
                    if ui
                        .add(
                            Button::new(RichText::new("🎧 FONE").small().strong().color(pfl_text))
                                .fill(pfl_fill)
                                .min_size(Vec2::new(72.0, 28.0)),
                        )
                        .on_hover_text("Pré-escuta no fone de ouvido (PFL)")
                        .clicked()
                    {
                        pfl = !pfl;
                        shared.pfl_cue.store(pfl, Ordering::Release);
                    }
                });
            });

            ui.add_space(6.0);

            // Pitch & Key Lock row
            Frame::new()
                .fill(BG_ELEVATED)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(4.0)
                .inner_margin(Vec2::new(8.0, 6.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let kl_fill = if key_lock {
                            KEY_LOCK_GREEN
                        } else {
                            Color32::from_rgb(55, 62, 74)
                        };
                        let kl_text_col = if key_lock {
                            Color32::from_rgb(10, 18, 12)
                        } else {
                            TEXT_MUTED
                        };
                        let kl_label = if key_lock {
                            "🔒 KEY LOCK ON (Timbre)"
                        } else {
                            "🔓 VINIL (Altera Timbre)"
                        };
                        if ui
                            .add(
                                Button::new(RichText::new(kl_label).small().strong().color(kl_text_col))
                                    .fill(kl_fill),
                            )
                            .on_hover_text("Mantém o tom/timbre original mesmo alterando o BPM/velocidade")
                            .clicked()
                        {
                            deck.set_tempo(tempo_ratio, !key_lock);
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(Button::new(RichText::new("0%").small()).min_size(Vec2::new(32.0, 20.0)))
                                .on_hover_text("Resetar pitch para velocidade original")
                                .clicked()
                            {
                                deck.set_tempo(1.0, key_lock);
                            }

                            let pct = (tempo_ratio - 1.0) * 100.0;
                            ui.label(
                                RichText::new(format!("{pct:+.1}%"))
                                    .monospace()
                                    .strong()
                                    .color(if pct.abs() < 0.05 { TEXT_MUTED } else { accent }),
                            );

                            let range_btn = format!("±{}%", state.pitch_range_pct as i32);
                            if ui
                                .add(Button::new(RichText::new(range_btn).small()).min_size(Vec2::new(42.0, 20.0)))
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

                    ui.add_space(4.0);

                    let max_delta = state.pitch_range_pct / 100.0;
                    let min_r = (1.0 - max_delta).max(0.5);
                    let max_r = (1.0 + max_delta).min(2.0);
                    let mut slider_ratio = tempo_ratio.clamp(min_r, max_r);
                    ui.spacing_mut().slider_width = ui.available_width();
                    let resp = ui.add(
                        egui::Slider::new(&mut slider_ratio, min_r..=max_r)
                            .show_value(false)
                            .step_by(0.001),
                    );
                    if resp.double_clicked() {
                        deck.set_tempo(1.0, key_lock);
                    } else if resp.changed() {
                        deck.set_tempo(slider_ratio, key_lock);
                    }
                });
        });

    action
}
