use crate::audio::deck::DeckId;
use crate::config::AutomixConfig;
use crate::library::db::{PlaylistEntry, TrackRecord};

#[derive(Clone, Debug, Default)]
pub struct DeckSnapshot {
    pub has_track: bool,
    pub playing: bool,
    pub finished: bool,
    pub duration_secs: f64,
    pub remaining_secs: f64,
    pub bpm: Option<f64>,
    pub tempo_ratio: f32,
    pub track_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AutomixState {
    Idle,
    Playing {
        active_deck: DeckId,
        preloaded_deck: Option<DeckId>,
        preloaded_track_id: Option<i64>,
    },
    Crossfading {
        from_deck: DeckId,
        to_deck: DeckId,
        progress: f32,
        duration_secs: f32,
    },
}

#[derive(Clone, Debug)]
pub enum AutomixAction {
    LoadTrack {
        deck: DeckId,
        track: Box<TrackRecord>,
        queue_index: usize,
    },
    PlayDeck(DeckId),
    PauseDeck(DeckId),
    SetCrossfader(f32),
    SetTempo {
        deck: DeckId,
        ratio: f32,
    },
    MarkPlayed(i64),
    StopAutomix(String),
}

#[derive(Clone, Copy, Debug)]
struct TempoReturn {
    deck: DeckId,
    from_ratio: f32,
    elapsed: f32,
    duration_secs: f32,
}

pub fn compute_sync_ratio(target_bpm: f64, source_bpm: f64) -> f32 {
    if !target_bpm.is_finite() || !source_bpm.is_finite() || target_bpm <= 0.0 || source_bpm <= 0.0
    {
        return 1.0;
    }
    let candidates = [source_bpm * 0.5, source_bpm, source_bpm * 2.0];
    let best = candidates
        .into_iter()
        .min_by(|a, b| {
            (target_bpm - a)
                .abs()
                .partial_cmp(&(target_bpm - b).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(source_bpm);
    (target_bpm / best).clamp(0.85, 1.18) as f32
}

pub struct AutomixController {
    pub state: AutomixState,
    pub active_playlist_id: Option<i64>,
    pub cursor: usize,
    pub current_queue_index: Option<usize>,
    pub mix_now_requested: bool,
    tempo_return: Option<TempoReturn>,
}

impl Default for AutomixController {
    fn default() -> Self {
        Self::new()
    }
}

impl AutomixController {
    pub fn new() -> Self {
        Self {
            state: AutomixState::Idle,
            active_playlist_id: None,
            cursor: 0,
            current_queue_index: None,
            mix_now_requested: false,
            tempo_return: None,
        }
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.state, AutomixState::Idle)
    }

    pub fn status_text(&self) -> String {
        match &self.state {
            AutomixState::Idle => "Desligado".to_string(),
            AutomixState::Playing {
                active_deck,
                preloaded_deck,
                ..
            } => {
                if let Some(next_d) = preloaded_deck {
                    format!(
                        "Ativo ({}) • Próxima pronta no {}",
                        active_deck.label(),
                        next_d.label()
                    )
                } else {
                    format!("Ativo ({}) • Fim da fila", active_deck.label())
                }
            }
            AutomixState::Crossfading {
                from_deck,
                to_deck,
                progress,
                ..
            } => {
                let pct = (progress.clamp(0.0, 1.0) * 100.0).round() as i32;
                format!(
                    "Mixando {} ➡ {} ({pct}%)",
                    from_deck.label(),
                    to_deck.label()
                )
            }
        }
    }

    pub fn stop(&mut self) {
        self.state = AutomixState::Idle;
        self.mix_now_requested = false;
        self.tempo_return = None;
    }

    pub fn trigger_mix_now(&mut self) {
        if matches!(self.state, AutomixState::Playing { .. }) {
            self.mix_now_requested = true;
        }
    }

    fn find_next_track(
        playlist: &[PlaylistEntry],
        from_cursor: usize,
        skip_played: bool,
        loop_playlist: bool,
        exclude_track_id: Option<i64>,
    ) -> Option<(usize, &TrackRecord)> {
        if playlist.is_empty() {
            return None;
        }
        let len = playlist.len();
        let search_len = if loop_playlist {
            len
        } else {
            len.saturating_sub(from_cursor)
        };

        for offset in 0..search_len {
            let idx = (from_cursor + offset) % len;
            let track = &playlist[idx].track;
            if skip_played && track.played_in_session {
                continue;
            }
            if exclude_track_id == Some(track.id) && len > 1 {
                continue;
            }
            return Some((idx, track));
        }

        // If exclude_track_id skipped the only remaining unplayed track, allow it
        if exclude_track_id.is_some() {
            for offset in 0..search_len {
                let idx = (from_cursor + offset) % len;
                let track = &playlist[idx].track;
                if skip_played && track.played_in_session {
                    continue;
                }
                return Some((idx, track));
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        playlist_id: i64,
        playlist: &[PlaylistEntry],
        start_idx: usize,
        deck_a: &DeckSnapshot,
        deck_b: &DeckSnapshot,
        crossfader: f32,
        cfg: &AutomixConfig,
    ) -> Vec<AutomixAction> {
        self.stop();
        self.active_playlist_id = Some(playlist_id);
        let mut actions = Vec::new();

        if playlist.is_empty() {
            actions.push(AutomixAction::StopAutomix(
                "Adicione músicas à playlist antes de ativar o Modo Auto.".to_string(),
            ));
            return actions;
        }

        // If one deck is already playing, adopt it seamlessly
        if deck_a.playing || deck_b.playing {
            let active_deck = if deck_a.playing && deck_b.playing {
                if crossfader <= 0.0 {
                    DeckId::A
                } else {
                    DeckId::B
                }
            } else if deck_a.playing {
                DeckId::A
            } else {
                DeckId::B
            };
            self.cursor = start_idx.min(playlist.len());
            self.state = AutomixState::Playing {
                active_deck,
                preloaded_deck: None,
                preloaded_track_id: None,
            };
            actions.push(AutomixAction::SetCrossfader(if active_deck == DeckId::A {
                -1.0
            } else {
                1.0
            }));
            return actions;
        }

        let start_from = start_idx.min(playlist.len().saturating_sub(1));
        let Some((idx, first_track)) = Self::find_next_track(
            playlist,
            start_from,
            cfg.skip_played,
            cfg.loop_playlist,
            None,
        ) else {
            actions.push(AutomixAction::StopAutomix(
                "Todas as músicas da playlist já foram tocadas nesta sessão.".to_string(),
            ));
            return actions;
        };

        self.cursor = (idx + 1) % playlist.len();
        if !cfg.loop_playlist && idx + 1 >= playlist.len() {
            self.cursor = playlist.len();
        }
        self.current_queue_index = Some(idx);

        actions.push(AutomixAction::SetCrossfader(-1.0));
        actions.push(AutomixAction::SetTempo {
            deck: DeckId::A,
            ratio: 1.0,
        });
        actions.push(AutomixAction::LoadTrack {
            deck: DeckId::A,
            track: Box::new(first_track.clone()),
            queue_index: idx,
        });
        actions.push(AutomixAction::PlayDeck(DeckId::A));

        self.state = AutomixState::Playing {
            active_deck: DeckId::A,
            preloaded_deck: None,
            preloaded_track_id: None,
        };

        actions
    }

    pub fn tick(
        &mut self,
        dt_secs: f32,
        playlist: &[PlaylistEntry],
        deck_a: &DeckSnapshot,
        deck_b: &DeckSnapshot,
        cfg: &AutomixConfig,
    ) -> Vec<AutomixAction> {
        let mut actions = Vec::new();
        if matches!(self.state, AutomixState::Idle) {
            return actions;
        }

        // Gentle 8s post-fade tempo glide back to 1.0x (0% pitch)
        if let Some(mut ret) = self.tempo_return {
            ret.elapsed += dt_secs;
            let t = (ret.elapsed / ret.duration_secs.max(0.1)).clamp(0.0, 1.0);
            let ratio = ret.from_ratio + (1.0 - ret.from_ratio) * t;
            actions.push(AutomixAction::SetTempo {
                deck: ret.deck,
                ratio,
            });
            if t >= 1.0 {
                self.tempo_return = None;
            } else {
                self.tempo_return = Some(ret);
            }
        }

        let snap = |d: DeckId| match d {
            DeckId::A => deck_a,
            DeckId::B => deck_b,
        };
        let other = |d: DeckId| match d {
            DeckId::A => DeckId::B,
            DeckId::B => DeckId::A,
        };

        match self.state.clone() {
            AutomixState::Idle => {}
            AutomixState::Playing {
                active_deck,
                mut preloaded_deck,
                mut preloaded_track_id,
            } => {
                let other_deck = other(active_deck);
                let active_snap = snap(active_deck);

                // Preload next track onto the idle deck
                if preloaded_deck.is_none()
                    && let Some((next_idx, next_track)) = Self::find_next_track(
                        playlist,
                        self.cursor,
                        cfg.skip_played,
                        cfg.loop_playlist,
                        active_snap.track_id,
                    )
                {
                    let next_cursor = if cfg.loop_playlist {
                        (next_idx + 1) % playlist.len()
                    } else {
                        next_idx + 1
                    };
                    self.cursor = next_cursor;
                    preloaded_deck = Some(other_deck);
                    preloaded_track_id = Some(next_track.id);
                    actions.push(AutomixAction::LoadTrack {
                        deck: other_deck,
                        track: Box::new(next_track.clone()),
                        queue_index: next_idx,
                    });
                    self.state = AutomixState::Playing {
                        active_deck,
                        preloaded_deck,
                        preloaded_track_id,
                    };
                }

                let trigger_secs = if active_snap.duration_secs > 1.0 {
                    cfg.trigger_remaining_secs
                        .min((active_snap.duration_secs * 0.45) as f32)
                        .max(1.0)
                } else {
                    cfg.trigger_remaining_secs
                };

                let should_mix = active_snap.finished
                    || self.mix_now_requested
                    || (active_snap.has_track
                        && active_snap.playing
                        && active_snap.duration_secs > 1.0
                        && active_snap.remaining_secs <= trigger_secs as f64);

                if should_mix {
                    self.mix_now_requested = false;
                    let other_snap = snap(other_deck);
                    if preloaded_deck == Some(other_deck)
                        && (other_snap.has_track || preloaded_track_id.is_some())
                    {
                        let start_ratio = if cfg.sync_bpm
                            && let (Some(a_bpm), Some(b_bpm)) = (active_snap.bpm, other_snap.bpm)
                        {
                            let target_live = a_bpm * active_snap.tempo_ratio as f64;
                            compute_sync_ratio(target_live, b_bpm)
                        } else {
                            1.0
                        };

                        // Cancel previous deck's tempo return if still running on `other_deck`
                        if self.tempo_return.is_some_and(|r| r.deck == other_deck) {
                            self.tempo_return = None;
                        }

                        actions.push(AutomixAction::SetTempo {
                            deck: other_deck,
                            ratio: start_ratio,
                        });
                        actions.push(AutomixAction::PlayDeck(other_deck));

                        let fade_dur = if active_snap.finished {
                            1.5
                        } else {
                            cfg.crossfade_secs.clamp(1.0, 20.0)
                        };

                        self.state = AutomixState::Crossfading {
                            from_deck: active_deck,
                            to_deck: other_deck,
                            progress: 0.0,
                            duration_secs: fade_dur,
                        };
                    } else if active_snap.finished {
                        if let Some(tid) = active_snap.track_id {
                            actions.push(AutomixAction::MarkPlayed(tid));
                        }
                        self.stop();
                        actions.push(AutomixAction::StopAutomix(
                            "Fim da playlist concluído.".to_string(),
                        ));
                    }
                }
            }
            AutomixState::Crossfading {
                from_deck,
                to_deck,
                mut progress,
                duration_secs,
            } => {
                progress += dt_secs / duration_secs.max(0.5);
                let from_snap = snap(from_deck);
                let to_snap = snap(to_deck);

                let clamped = progress.clamp(0.0, 1.0);
                let xf = match (from_deck, to_deck) {
                    (DeckId::A, DeckId::B) => -1.0 + 2.0 * clamped,
                    (DeckId::B, DeckId::A) => 1.0 - 2.0 * clamped,
                    _ => 0.0,
                };
                actions.push(AutomixAction::SetCrossfader(xf));

                if progress >= 1.0 || from_snap.finished {
                    let final_xf = if to_deck == DeckId::B { 1.0 } else { -1.0 };
                    actions.push(AutomixAction::SetCrossfader(final_xf));
                    actions.push(AutomixAction::PauseDeck(from_deck));
                    if let Some(tid) = from_snap.track_id {
                        actions.push(AutomixAction::MarkPlayed(tid));
                    }

                    if (to_snap.tempo_ratio - 1.0).abs() > 0.005 {
                        self.tempo_return = Some(TempoReturn {
                            deck: to_deck,
                            from_ratio: to_snap.tempo_ratio,
                            elapsed: 0.0,
                            duration_secs: 8.0,
                        });
                    }

                    self.state = AutomixState::Playing {
                        active_deck: to_deck,
                        preloaded_deck: None,
                        preloaded_track_id: None,
                    };
                } else {
                    self.state = AutomixState::Crossfading {
                        from_deck,
                        to_deck,
                        progress,
                        duration_secs,
                    };
                }
            }
        }

        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_entry(id: i64, title: &str, bpm: Option<f64>, played: bool) -> PlaylistEntry {
        PlaylistEntry {
            item_id: id,
            playlist_id: 1,
            position: (id - 1) as usize,
            track: TrackRecord {
                id,
                path: format!("/music/{title}.mp3"),
                filename: format!("{title}.mp3"),
                title: title.to_string(),
                artist: "DJ".to_string(),
                album: String::new(),
                duration_secs: 180.0,
                bpm,
                bpm_source: "analyzed".to_string(),
                waveform_peaks: Vec::new(),
                play_count: 0,
                last_played_at: None,
                file_mtime: 0,
                played_in_session: played,
                saved_pitch_semitones: None,
                saved_formant_semitones: None,
                saved_formant_auto: true,
                quality_rating: 0,
                stage_note: String::new(),
                lufs_integrated: None,
            },
        }
    }

    #[test]
    fn test_automix_full_transition_with_bpm_sync_and_skip_played() {
        let mut playlist = vec![
            mk_entry(1, "Track 1", Some(124.0), false),
            mk_entry(2, "Track 2 Played", Some(126.0), true),
            mk_entry(3, "Track 3", Some(128.0), false),
        ];
        let mut ctrl = AutomixController::new();
        let cfg = AutomixConfig {
            crossfade_secs: 4.0,
            trigger_remaining_secs: 6.0,
            sync_bpm: true,
            skip_played: true,
            loop_playlist: false,
        };

        let mut a = DeckSnapshot::default();
        let mut b = DeckSnapshot::default();

        // Start automix: should load Track 1 into Deck A and play
        let start_actions = ctrl.start(1, &playlist, 0, &a, &b, 0.0, &cfg);
        assert!(start_actions.iter().any(|act| matches!(
            act,
            AutomixAction::LoadTrack {
                deck: DeckId::A,
                track,
                ..
            } if track.id == 1
        )));
        a.has_track = true;
        a.playing = true;
        a.duration_secs = 180.0;
        a.remaining_secs = 30.0;
        a.bpm = Some(124.0);
        a.tempo_ratio = 1.0;
        a.track_id = Some(1);

        // First tick should skip Track 2 (already played) and preload Track 3 into Deck B
        let tick1 = ctrl.tick(0.5, &playlist, &a, &b, &cfg);
        assert!(tick1.iter().any(|act| matches!(
            act,
            AutomixAction::LoadTrack {
                deck: DeckId::B,
                track,
                ..
            } if track.id == 3
        )));
        b.has_track = true;
        b.bpm = Some(128.0);
        b.tempo_ratio = 1.0;
        b.duration_secs = 180.0;
        b.remaining_secs = 180.0;
        b.track_id = Some(3);

        // Approach end of Track 1 (remaining <= 6s) -> triggers crossfade and BPM sync!
        a.remaining_secs = 5.0;
        let tick2 = ctrl.tick(0.5, &playlist, &a, &b, &cfg);
        assert!(matches!(
            ctrl.state,
            AutomixState::Crossfading {
                from_deck: DeckId::A,
                to_deck: DeckId::B,
                ..
            }
        ));
        let sync_ratio = tick2.iter().find_map(|act| match act {
            AutomixAction::SetTempo {
                deck: DeckId::B,
                ratio,
            } => Some(*ratio),
            _ => None,
        });
        // 124 / 128 = 0.96875
        assert!((sync_ratio.unwrap() - (124.0 / 128.0)).abs() < 0.002);
        b.playing = true;
        b.tempo_ratio = sync_ratio.unwrap();

        // Advance crossfade to completion (4.0s)
        for _ in 0..8 {
            let acts = ctrl.tick(0.5, &playlist, &a, &b, &cfg);
            if acts.iter().any(|x| matches!(x, AutomixAction::MarkPlayed(1))) {
                playlist[0].track.played_in_session = true;
            }
        }

        assert!(matches!(
            ctrl.state,
            AutomixState::Playing {
                active_deck: DeckId::B,
                ..
            }
        ));
        assert!(playlist[0].track.played_in_session);
    }

    #[test]
    fn test_compute_sync_ratio_octave_matching() {
        // 140 BPM target vs 70 BPM track -> 70 * 2 = 140 -> ratio 1.0
        assert!((compute_sync_ratio(140.0, 70.0) - 1.0).abs() < 1e-4);
        // 128 BPM target vs 124 BPM track -> 128 / 124
        assert!((compute_sync_ratio(128.0, 124.0) - (128.0 / 124.0) as f32).abs() < 1e-4);
    }
}
