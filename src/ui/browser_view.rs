use crate::audio::deck::DeckId;
use crate::automix::AutomixController;
use crate::config::AutomixConfig;
use crate::library::db::{
    PlayedFilter, PlaylistEntry, PlaylistRecord, SearchFilter, SortColumn, TrackRecord,
};
use crate::ui::theme::{
    AUTOMIX_PURPLE, BG_ELEVATED, BG_PANEL, BORDER_SUBTLE, DECK_A, DECK_B, KEY_LOCK_GREEN,
    TEXT_MUTED, TEXT_PRIMARY, WARN_RED, format_time,
};
use egui::{Align, Button, Color32, Frame, Layout, RichText, Slider, Stroke, TextEdit, Ui, Vec2};
use egui_extras::{Column, TableBuilder};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserSelection {
    Library,
    Playlist(i64),
}

pub struct BrowserUiState {
    pub selection: BrowserSelection,
    pub target_playlist_id: Option<i64>,
    pub new_playlist_name: String,
    pub renaming_playlist: Option<(i64, String)>,
    pub focus_search_requested: bool,
    pub bpm_filter_enabled: bool,
    pub scan_status: Option<String>,
}

impl Default for BrowserUiState {
    fn default() -> Self {
        Self {
            selection: BrowserSelection::Library,
            target_playlist_id: None,
            new_playlist_name: String::new(),
            renaming_playlist: None,
            focus_search_requested: false,
            bpm_filter_enabled: false,
            scan_status: None,
        }
    }
}

pub enum BrowserAction {
    AddMusicFolder,
    RescanFolders,
    AnalyzePendingBpms,
    ResetSessionPlayed,
    SelectLibrary,
    SelectPlaylist,
    CreatePlaylist(String),
    RenamePlaylist(i64, String),
    DeletePlaylist(i64),
    ImportM3u8,
    ExportM3u8(i64),
    SearchChanged,
    LoadTrack { deck: DeckId, track: Box<TrackRecord> },
    TogglePlayed { track_id: i64, new_state: bool },
    AddToPlaylist { playlist_id: i64, track_id: i64 },
    RemovePlaylistItem(i64),
    MovePlaylistItem { playlist_id: i64, from_idx: usize, to_idx: usize },
    ShufflePlaylist(i64),
    ClearPlaylist(i64),
    ToggleAutomix(i64),
    AutomixMixNow,
    SaveAutomixConfig,
}

#[allow(clippy::too_many_arguments)]
pub fn draw_browser_panel(
    ui: &mut Ui,
    ui_state: &mut BrowserUiState,
    filter: &mut SearchFilter,
    tracks: &[TrackRecord],
    total_counts: (usize, usize),
    playlists: &[PlaylistRecord],
    playlist_entries: &[PlaylistEntry],
    automix: &AutomixController,
    automix_cfg: &mut AutomixConfig,
    reference_bpm: Option<f64>,
    analysis_pending: usize,
) -> Vec<BrowserAction> {
    let mut actions = Vec::new();

    // Ensure target playlist points to a valid playlist if one exists
    if let Some(tid) = ui_state.target_playlist_id
        && !playlists.iter().any(|p| p.id == tid)
    {
        ui_state.target_playlist_id = playlists.first().map(|p| p.id);
    }
    if ui_state.target_playlist_id.is_none() {
        ui_state.target_playlist_id = playlists.first().map(|p| p.id);
    }

    Frame::new()
        .fill(BG_PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            let avail_h = ui.available_height().max(180.0);
            ui.horizontal_top(|ui| {
                // LEFT SIDEBAR: Folders & Playlists
                Frame::new()
                    .fill(BG_ELEVATED)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(4.0)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.set_width(215.0);
                        ui.set_min_height(avail_h - 4.0);

                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    Button::new(RichText::new("+ Pasta").small().strong())
                                        .min_size(Vec2::new(82.0, 24.0)),
                                )
                                .on_hover_text("Adicionar pasta com suas músicas (MP3, WAV, FLAC...)")
                                .clicked()
                            {
                                actions.push(BrowserAction::AddMusicFolder);
                            }
                            if ui
                                .add(
                                    Button::new(RichText::new("Reescanear").small())
                                        .min_size(Vec2::new(72.0, 24.0)),
                                )
                                .clicked()
                            {
                                actions.push(BrowserAction::RescanFolders);
                            }
                        });

                        ui.horizontal(|ui| {
                            let bpm_btn_text = if analysis_pending > 0 {
                                format!("BPM ({analysis_pending}...)")
                            } else {
                                "Analisar BPMs".to_string()
                            };
                            if ui
                                .add(Button::new(RichText::new(bpm_btn_text).small()))
                                .on_hover_text("Analisar BPM e waveform das faixas pendentes em segundo plano")
                                .clicked()
                            {
                                actions.push(BrowserAction::AnalyzePendingBpms);
                            }

                            if ui
                                .add(Button::new(RichText::new("Nova Sessão").small()))
                                .on_hover_text("Limpa a marcação verde 'Já tocada' da sessão atual")
                                .clicked()
                            {
                                actions.push(BrowserAction::ResetSessionPlayed);
                            }
                        });

                        if let Some(status) = &ui_state.scan_status {
                            ui.label(RichText::new(status).small().color(DECK_A));
                        }

                        ui.separator();

                        // Biblioteca button
                        let lib_selected = ui_state.selection == BrowserSelection::Library;
                        let lib_btn = Button::new(
                            RichText::new(format!(
                                "📚 Biblioteca ({} • {}✓)",
                                total_counts.0, total_counts.1
                            ))
                            .strong(),
                        )
                        .fill(if lib_selected {
                            Color32::from_rgba_unmultiplied(41, 182, 246, 55)
                        } else {
                            BG_PANEL
                        })
                        .min_size(Vec2::new(195.0, 26.0));
                        if ui.add(lib_btn).clicked() {
                            ui_state.selection = BrowserSelection::Library;
                            actions.push(BrowserAction::SelectLibrary);
                        }

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("PLAYLISTS").small().strong().color(TEXT_MUTED));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(Button::new(RichText::new("Importar").small()))
                                    .on_hover_text("Importar playlist M3U / M3U8")
                                    .clicked()
                                {
                                    actions.push(BrowserAction::ImportM3u8);
                                }
                            });
                        });

                        // Create playlist input
                        ui.horizontal(|ui| {
                            let resp = ui.add(
                                TextEdit::singleline(&mut ui_state.new_playlist_name)
                                    .hint_text("Nova playlist...")
                                    .desired_width(136.0),
                            );
                            let enter = resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if (ui.button("+").clicked() || enter)
                                && !ui_state.new_playlist_name.trim().is_empty()
                            {
                                let name = ui_state.new_playlist_name.trim().to_string();
                                ui_state.new_playlist_name.clear();
                                actions.push(BrowserAction::CreatePlaylist(name));
                            }
                        });

                        // Playlists list
                        egui::ScrollArea::vertical()
                            .id_salt("playlists_sidebar_scroll")
                            .max_height((avail_h - 175.0).max(80.0))
                            .show(ui, |ui| {
                                for pl in playlists {
                                    let is_selected =
                                        ui_state.selection == BrowserSelection::Playlist(pl.id);
                                    let is_auto = automix.is_active()
                                        && automix.active_playlist_id == Some(pl.id);

                                    let mut finish_rename = false;
                                    let is_renaming = if let Some((ren_id, ren_buf)) =
                                        &mut ui_state.renaming_playlist
                                        && *ren_id == pl.id
                                    {
                                        ui.horizontal(|ui| {
                                            let r = ui.add(
                                                TextEdit::singleline(ren_buf).desired_width(135.0),
                                            );
                                            let commit = ui.button("OK").clicked()
                                                || (r.lost_focus()
                                                    && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                                            if commit {
                                                let n = ren_buf.trim().to_string();
                                                if !n.is_empty() {
                                                    actions.push(BrowserAction::RenamePlaylist(
                                                        pl.id, n,
                                                    ));
                                                }
                                                finish_rename = true;
                                            }
                                        });
                                        true
                                    } else {
                                        false
                                    };
                                    if finish_rename {
                                        ui_state.renaming_playlist = None;
                                    }
                                    if is_renaming {
                                        continue;
                                    }

                                    let prefix = if is_auto { "▶ " } else { "🎵 " };
                                    let label = format!("{prefix}{} ({})", pl.name, pl.track_count);
                                    let fill = if is_auto {
                                        Color32::from_rgba_unmultiplied(171, 71, 188, 65)
                                    } else if is_selected {
                                        Color32::from_rgba_unmultiplied(41, 182, 246, 45)
                                    } else {
                                        BG_PANEL
                                    };
                                    if ui
                                        .add(
                                            Button::new(RichText::new(label).small())
                                                .fill(fill)
                                                .min_size(Vec2::new(192.0, 24.0)),
                                        )
                                        .clicked()
                                    {
                                        ui_state.selection = BrowserSelection::Playlist(pl.id);
                                        ui_state.target_playlist_id = Some(pl.id);
                                        actions.push(BrowserAction::SelectPlaylist);
                                    }
                                }
                            });

                        // Selected playlist quick tools
                        if let BrowserSelection::Playlist(pid) = ui_state.selection
                            && let Some(pl) = playlists.iter().find(|p| p.id == pid)
                        {
                            ui.separator();
                            ui.horizontal(|ui| {
                                if ui.button(RichText::new("Renomear").small()).clicked() {
                                    ui_state.renaming_playlist =
                                        Some((pl.id, pl.name.clone()));
                                }
                                if ui.button(RichText::new("Exportar").small()).clicked() {
                                    actions.push(BrowserAction::ExportM3u8(pl.id));
                                }
                                if ui
                                    .button(RichText::new("Excluir").small().color(WARN_RED))
                                    .clicked()
                                {
                                    actions.push(BrowserAction::DeletePlaylist(pl.id));
                                    ui_state.selection = BrowserSelection::Library;
                                }
                            });
                        }
                    });

                ui.add_space(6.0);

                // RIGHT MAIN AREA
                ui.vertical(|ui| {
                    match ui_state.selection {
                        BrowserSelection::Library => {
                            draw_library_area(
                                ui,
                                ui_state,
                                filter,
                                tracks,
                                playlists,
                                reference_bpm,
                                &mut actions,
                            );
                        }
                        BrowserSelection::Playlist(pid) => {
                            let pl_name = playlists
                                .iter()
                                .find(|p| p.id == pid)
                                .map(|p| p.name.as_str())
                                .unwrap_or("Playlist");
                            draw_playlist_area(
                                ui,
                                pid,
                                pl_name,
                                playlist_entries,
                                automix,
                                automix_cfg,
                                &mut actions,
                            );
                        }
                    }
                });
            });
        });

    actions
}

#[allow(clippy::too_many_arguments)]
fn draw_library_area(
    ui: &mut Ui,
    ui_state: &mut BrowserUiState,
    filter: &mut SearchFilter,
    tracks: &[TrackRecord],
    playlists: &[PlaylistRecord],
    reference_bpm: Option<f64>,
    actions: &mut Vec<BrowserAction>,
) {
    // Search & Filters toolbar
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("🔍").strong());
        let search_resp = ui.add(
            TextEdit::singleline(&mut filter.query)
                .hint_text("Pesquisar título, artista, pasta... (Ctrl+F)")
                .desired_width(250.0),
        );
        if ui_state.focus_search_requested {
            search_resp.request_focus();
            ui_state.focus_search_requested = false;
        }
        if search_resp.changed() {
            actions.push(BrowserAction::SearchChanged);
        }
        if !filter.query.is_empty() && ui.button("✕").clicked() {
            filter.query.clear();
            actions.push(BrowserAction::SearchChanged);
        }

        ui.separator();

        for (pf, label) in [
            (PlayedFilter::All, "Todas"),
            (PlayedFilter::Unplayed, "Não tocadas"),
            (PlayedFilter::Played, "Já tocadas ✓"),
        ] {
            let selected = filter.played_filter == pf;
            if ui
                .selectable_label(selected, RichText::new(label).small())
                .clicked()
                && !selected
            {
                filter.played_filter = pf;
                actions.push(BrowserAction::SearchChanged);
            }
        }

        let bpm_label = match reference_bpm {
            Some(b) => format!("BPM ≈ {:.0} (±8)", b),
            None => "BPM próximo".to_string(),
        };
        if ui
            .add_enabled(
                reference_bpm.is_some(),
                Button::new(RichText::new(bpm_label).small()).fill(if ui_state.bpm_filter_enabled {
                    Color32::from_rgba_unmultiplied(41, 182, 246, 55)
                } else {
                    BG_ELEVATED
                }),
            )
            .clicked()
        {
            ui_state.bpm_filter_enabled = !ui_state.bpm_filter_enabled;
            filter.bpm_center = if ui_state.bpm_filter_enabled {
                reference_bpm
            } else {
                None
            };
            actions.push(BrowserAction::SearchChanged);
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !playlists.is_empty() {
                let target_name = playlists
                    .iter()
                    .find(|p| Some(p.id) == ui_state.target_playlist_id)
                    .map(|p| p.name.as_str())
                    .unwrap_or("Playlist");
                egui::ComboBox::from_id_salt("target_pl_combo")
                    .selected_text(format!("+PL: {target_name}"))
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        for pl in playlists {
                            ui.selectable_value(
                                &mut ui_state.target_playlist_id,
                                Some(pl.id),
                                &pl.name,
                            );
                        }
                    });
            }
            ui.label(
                RichText::new(format!("{} faixas", tracks.len()))
                    .small()
                    .color(TEXT_MUTED),
            );
        });
    });

    ui.add_space(4.0);

    // Track Table
    let target_pl = ui_state.target_playlist_id;
    TableBuilder::new(ui)
        .id_salt("library_tracks_table")
        .striped(true)
        .resizable(true)
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::exact(36.0)) // Played ✓
        .column(Column::remainder().at_least(150.0)) // Title
        .column(Column::initial(145.0).at_least(80.0)) // Artist
        .column(Column::exact(62.0)) // BPM
        .column(Column::exact(58.0)) // Duration
        .column(Column::exact(42.0)) // Play count
        .column(Column::exact(118.0)) // Actions
        .header(22.0, |mut header| {
            header.col(|ui| {
                ui.label(RichText::new("✓").small().strong().color(TEXT_MUTED));
            });
            header.col(|ui| {
                if sort_header_btn(ui, "Título", SortColumn::Title, filter) {
                    actions.push(BrowserAction::SearchChanged);
                }
            });
            header.col(|ui| {
                if sort_header_btn(ui, "Artista", SortColumn::Artist, filter) {
                    actions.push(BrowserAction::SearchChanged);
                }
            });
            header.col(|ui| {
                if sort_header_btn(ui, "BPM", SortColumn::Bpm, filter) {
                    actions.push(BrowserAction::SearchChanged);
                }
            });
            header.col(|ui| {
                if sort_header_btn(ui, "Duração", SortColumn::Duration, filter) {
                    actions.push(BrowserAction::SearchChanged);
                }
            });
            header.col(|ui| {
                if sort_header_btn(ui, "Toc.", SortColumn::PlayCount, filter) {
                    actions.push(BrowserAction::SearchChanged);
                }
            });
            header.col(|ui| {
                ui.label(RichText::new("Carregar").small().strong().color(TEXT_MUTED));
            });
        })
        .body(|body| {
            body.rows(24.0, tracks.len(), |mut row| {
                let track = &tracks[row.index()];
                let text_col = if track.played_in_session {
                    KEY_LOCK_GREEN
                } else {
                    TEXT_PRIMARY
                };

                row.col(|ui| {
                    let badge = if track.played_in_session { "✓" } else { "○" };
                    let col = if track.played_in_session {
                        KEY_LOCK_GREEN
                    } else {
                        TEXT_MUTED
                    };
                    if ui
                        .add(
                            Button::new(RichText::new(badge).small().strong().color(col))
                                .frame(false),
                        )
                        .on_hover_text(if track.played_in_session {
                            "Já tocada nesta sessão (clique para desmarcar)"
                        } else {
                            "Não tocada (clique para marcar como tocada)"
                        })
                        .clicked()
                    {
                        actions.push(BrowserAction::TogglePlayed {
                            track_id: track.id,
                            new_state: !track.played_in_session,
                        });
                    }
                });

                row.col(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&track.title).color(text_col)).truncate(),
                    )
                    .on_hover_text(&track.path);
                });

                row.col(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&track.artist).color(TEXT_MUTED))
                            .truncate(),
                    );
                });

                row.col(|ui| {
                    let bpm_txt = track
                        .bpm
                        .map(|b| format!("{b:.1}"))
                        .unwrap_or_else(|| "...".to_string());
                    ui.label(RichText::new(bpm_txt).monospace().small().color(TEXT_PRIMARY));
                });

                row.col(|ui| {
                    ui.label(
                        RichText::new(format_time(track.duration_secs))
                            .monospace()
                            .small()
                            .color(TEXT_MUTED),
                    );
                });

                row.col(|ui| {
                    ui.label(
                        RichText::new(format!("{}", track.play_count))
                            .monospace()
                            .small()
                            .color(TEXT_MUTED),
                    );
                });

                row.col(|ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                Button::new(RichText::new("A").small().strong().color(DECK_A))
                                    .min_size(Vec2::new(26.0, 20.0)),
                            )
                            .on_hover_text("Carregar no Deck A")
                            .clicked()
                        {
                            actions.push(BrowserAction::LoadTrack {
                                deck: DeckId::A,
                                track: Box::new(track.clone()),
                            });
                        }
                        if ui
                            .add(
                                Button::new(RichText::new("B").small().strong().color(DECK_B))
                                    .min_size(Vec2::new(26.0, 20.0)),
                            )
                            .on_hover_text("Carregar no Deck B")
                            .clicked()
                        {
                            actions.push(BrowserAction::LoadTrack {
                                deck: DeckId::B,
                                track: Box::new(track.clone()),
                            });
                        }
                        if let Some(pid) = target_pl
                            && ui
                                .add(
                                    Button::new(RichText::new("+PL").small())
                                        .min_size(Vec2::new(34.0, 20.0)),
                                )
                                .on_hover_text("Adicionar à playlist selecionada")
                                .clicked()
                        {
                            actions.push(BrowserAction::AddToPlaylist {
                                playlist_id: pid,
                                track_id: track.id,
                            });
                        }
                    });
                });
            });
        });
}

fn sort_header_btn(
    ui: &mut Ui,
    label: &str,
    col: SortColumn,
    filter: &mut SearchFilter,
) -> bool {
    let active = filter.sort_col == col;
    let arrow = if active {
        if filter.sort_asc { " ▲" } else { " ▼" }
    } else {
        ""
    };
    let text = format!("{label}{arrow}");
    let rich = if active {
        RichText::new(text).small().strong().color(DECK_A)
    } else {
        RichText::new(text).small().strong().color(TEXT_MUTED)
    };
    if ui.add(Button::new(rich).frame(false)).clicked() {
        if active {
            filter.sort_asc = !filter.sort_asc;
        } else {
            filter.sort_col = col;
            filter.sort_asc = true;
        }
        return true;
    }
    false
}

fn draw_playlist_area(
    ui: &mut Ui,
    playlist_id: i64,
    playlist_name: &str,
    entries: &[PlaylistEntry],
    automix: &AutomixController,
    cfg: &mut AutomixConfig,
    actions: &mut Vec<BrowserAction>,
) {
    let is_this_automix =
        automix.is_active() && automix.active_playlist_id == Some(playlist_id);

    // Automix Control Strip ("Modo Auto")
    Frame::new()
        .fill(BG_ELEVATED)
        .stroke(Stroke::new(
            1.0_f32,
            if is_this_automix {
                AUTOMIX_PURPLE
            } else {
                BORDER_SUBTLE
            },
        ))
        .corner_radius(4.0)
        .inner_margin(Vec2::new(8.0, 6.0))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("Playlist: {playlist_name} ({})", entries.len()))
                        .strong()
                        .color(TEXT_PRIMARY),
                );

                let auto_label = if is_this_automix {
                    "⏹ PARAR MODO AUTO"
                } else {
                    "▶ ATIVAR MODO AUTO"
                };
                let auto_fill = if is_this_automix {
                    AUTOMIX_PURPLE
                } else {
                    Color32::from_rgb(66, 42, 82)
                };
                if ui
                    .add_enabled(
                        !entries.is_empty(),
                        Button::new(RichText::new(auto_label).small().strong().color(Color32::WHITE))
                            .fill(auto_fill),
                    )
                    .clicked()
                {
                    actions.push(BrowserAction::ToggleAutomix(playlist_id));
                }

                if ui
                    .add_enabled(
                        is_this_automix,
                        Button::new(RichText::new("⏭ Mix Agora").small()),
                    )
                    .on_hover_text("Inicia a transição imediata para a próxima música")
                    .clicked()
                {
                    actions.push(BrowserAction::AutomixMixNow);
                }

                ui.separator();

                ui.label(RichText::new("Crossfade:").small().color(TEXT_MUTED));
                ui.spacing_mut().slider_width = 75.0;
                if ui
                    .add(Slider::new(&mut cfg.crossfade_secs, 2.0..=16.0).step_by(1.0).suffix("s"))
                    .changed()
                {
                    cfg.trigger_remaining_secs = cfg.crossfade_secs + 1.0;
                    actions.push(BrowserAction::SaveAutomixConfig);
                }

                if ui.checkbox(&mut cfg.sync_bpm, "Sync BPM").changed() {
                    actions.push(BrowserAction::SaveAutomixConfig);
                }
                if ui.checkbox(&mut cfg.skip_played, "Pular tocadas").changed() {
                    actions.push(BrowserAction::SaveAutomixConfig);
                }
                if ui.checkbox(&mut cfg.loop_playlist, "Repetir").changed() {
                    actions.push(BrowserAction::SaveAutomixConfig);
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(RichText::new("Limpar").small()).clicked() {
                        actions.push(BrowserAction::ClearPlaylist(playlist_id));
                    }
                    if ui.button(RichText::new("🔀 Embaralhar").small()).clicked() {
                        actions.push(BrowserAction::ShufflePlaylist(playlist_id));
                    }
                });
            });

            if is_this_automix {
                ui.label(
                    RichText::new(format!("Status Automix: {}", automix.status_text()))
                        .small()
                        .strong()
                        .color(AUTOMIX_PURPLE),
                );
            }
        });

    ui.add_space(4.0);

    let len = entries.len();
    TableBuilder::new(ui)
        .id_salt("playlist_items_table")
        .striped(true)
        .resizable(true)
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::exact(30.0)) // #
        .column(Column::exact(32.0)) // ✓
        .column(Column::remainder().at_least(150.0)) // Title
        .column(Column::initial(140.0).at_least(80.0)) // Artist
        .column(Column::exact(60.0)) // BPM
        .column(Column::exact(56.0)) // Duration
        .column(Column::exact(152.0)) // Actions
        .header(22.0, |mut header| {
            header.col(|ui| {
                ui.label(RichText::new("#").small().strong().color(TEXT_MUTED));
            });
            header.col(|ui| {
                ui.label(RichText::new("✓").small().strong().color(TEXT_MUTED));
            });
            header.col(|ui| {
                ui.label(RichText::new("Título").small().strong().color(TEXT_MUTED));
            });
            header.col(|ui| {
                ui.label(RichText::new("Artista").small().strong().color(TEXT_MUTED));
            });
            header.col(|ui| {
                ui.label(RichText::new("BPM").small().strong().color(TEXT_MUTED));
            });
            header.col(|ui| {
                ui.label(RichText::new("Duração").small().strong().color(TEXT_MUTED));
            });
            header.col(|ui| {
                ui.label(RichText::new("Ordem / Decks").small().strong().color(TEXT_MUTED));
            });
        })
        .body(|body| {
            body.rows(24.0, len, |mut row| {
                let idx = row.index();
                let entry = &entries[idx];
                let track = &entry.track;
                let is_current = is_this_automix && automix.current_queue_index == Some(idx);

                let row_col = if is_current {
                    AUTOMIX_PURPLE
                } else if track.played_in_session {
                    KEY_LOCK_GREEN
                } else {
                    TEXT_PRIMARY
                };

                row.col(|ui| {
                    ui.label(RichText::new(format!("{}", idx + 1)).small().color(TEXT_MUTED));
                });

                row.col(|ui| {
                    let badge = if track.played_in_session { "✓" } else { "○" };
                    let col = if track.played_in_session {
                        KEY_LOCK_GREEN
                    } else {
                        TEXT_MUTED
                    };
                    if ui
                        .add(
                            Button::new(RichText::new(badge).small().strong().color(col))
                                .frame(false),
                        )
                        .clicked()
                    {
                        actions.push(BrowserAction::TogglePlayed {
                            track_id: track.id,
                            new_state: !track.played_in_session,
                        });
                    }
                });

                row.col(|ui| {
                    let prefix = if is_current { "▶ " } else { "" };
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{prefix}{}", track.title)).color(row_col),
                        )
                        .truncate(),
                    );
                });

                row.col(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&track.artist).color(TEXT_MUTED))
                            .truncate(),
                    );
                });

                row.col(|ui| {
                    let bpm_txt = track
                        .bpm
                        .map(|b| format!("{b:.1}"))
                        .unwrap_or_else(|| "...".to_string());
                    ui.label(RichText::new(bpm_txt).monospace().small());
                });

                row.col(|ui| {
                    ui.label(
                        RichText::new(format_time(track.duration_secs))
                            .monospace()
                            .small()
                            .color(TEXT_MUTED),
                    );
                });

                row.col(|ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                idx > 0,
                                Button::new(RichText::new("↑").small()).min_size(Vec2::new(22.0, 20.0)),
                            )
                            .clicked()
                        {
                            actions.push(BrowserAction::MovePlaylistItem {
                                playlist_id,
                                from_idx: idx,
                                to_idx: idx - 1,
                            });
                        }
                        if ui
                            .add_enabled(
                                idx + 1 < len,
                                Button::new(RichText::new("↓").small()).min_size(Vec2::new(22.0, 20.0)),
                            )
                            .clicked()
                        {
                            actions.push(BrowserAction::MovePlaylistItem {
                                playlist_id,
                                from_idx: idx,
                                to_idx: idx + 1,
                            });
                        }
                        if ui
                            .add(
                                Button::new(RichText::new("A").small().strong().color(DECK_A))
                                    .min_size(Vec2::new(24.0, 20.0)),
                            )
                            .clicked()
                        {
                            actions.push(BrowserAction::LoadTrack {
                                deck: DeckId::A,
                                track: Box::new(track.clone()),
                            });
                        }
                        if ui
                            .add(
                                Button::new(RichText::new("B").small().strong().color(DECK_B))
                                    .min_size(Vec2::new(24.0, 20.0)),
                            )
                            .clicked()
                        {
                            actions.push(BrowserAction::LoadTrack {
                                deck: DeckId::B,
                                track: Box::new(track.clone()),
                            });
                        }
                        if ui
                            .add(
                                Button::new(RichText::new("✕").small().color(WARN_RED))
                                    .min_size(Vec2::new(22.0, 20.0)),
                            )
                            .clicked()
                        {
                            actions.push(BrowserAction::RemovePlaylistItem(entry.item_id));
                        }
                    });
                });
            });
        });
}
