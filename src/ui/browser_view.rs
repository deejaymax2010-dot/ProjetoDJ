use crate::audio::deck::DeckId;
use crate::automix::AutomixController;
use crate::config::AutomixConfig;
use crate::library::db::{
    PlayedFilter, PlaylistEntry, PlaylistRecord, SearchFilter, SortColumn, TrackRecord,
};
use crate::library::{display_path_string, is_supported_video_ext};
use crate::library::fs_browser::{
    HdAudioFileEntry, HdBrowserState, HdFolderEntry, format_file_size, path_breadcrumbs,
};
use crate::ui::theme::{
    AUTOMIX_PURPLE, BG_ELEVATED, BG_PANEL, BORDER_SUBTLE, DARK_TEXT_ON_ACCENT, DECK_A, DECK_B,
    KEY_LOCK_GREEN, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WARN_AMBER, WARN_RED, format_time,
    scaled,
};
use egui::{
    Align, Button, Color32, Frame, Layout, RichText, Slider, Stroke, TextEdit, TextWrapMode, Ui,
    Vec2,
};
use egui_extras::{Column, TableBuilder};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserSelection {
    Library,
    HardDrive,
    Playlist(i64),
}

pub struct BrowserUiState {
    pub selection: BrowserSelection,
    pub target_playlist_id: Option<i64>,
    pub new_playlist_name: String,
    pub renaming_playlist: Option<(i64, String)>,
    pub focus_search_requested: bool,
    #[allow(dead_code)]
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
    SelectHardDrive,
    SelectPlaylist,
    CreatePlaylist(String),
    RenamePlaylist(i64, String),
    DeletePlaylist(i64),
    ImportM3u8,
    ExportM3u8(i64),
    SearchChanged,
    LoadTrack { deck: DeckId, track: Box<TrackRecord> },
    LoadTrackAuto { track: Box<TrackRecord> },
    PreviewTrack { track: Box<TrackRecord> },
    SetTrackQuality { track_id: i64, rating: u8 },
    AddToPlaylist { playlist_id: i64, track_id: i64 },
    RemovePlaylistItem(i64),
    MovePlaylistItem { playlist_id: i64, from_idx: usize, to_idx: usize },
    ShufflePlaylist(i64),
    ClearPlaylist(i64),
    ToggleAutomix(i64),
    AutomixMixNow,
    SaveAutomixConfig,
    HdNavigate(PathBuf),
    HdGoUp,
    HdGoBack,
    HdRefresh,
    HdToggleExpand(PathBuf),
    HdImportCurrentFolder,
    HdIndexFolder(PathBuf),
    HdRemoveSavedFolder(String),
    HdLoadFile { deck: DeckId, path: PathBuf },
    HdLoadFileAuto { path: PathBuf },
    HdPreviewFile { path: PathBuf },
    HdAddFileToPlaylist { playlist_id: i64, path: PathBuf },
}

#[allow(clippy::too_many_arguments)]
pub fn draw_browser_panel(
    ui: &mut Ui,
    ui_state: &mut BrowserUiState,
    hd: &mut HdBrowserState,
    filter: &mut SearchFilter,
    tracks: &[TrackRecord],
    total_counts: (usize, usize),
    playlists: &[PlaylistRecord],
    playlist_entries: &[PlaylistEntry],
    music_folders: &[String],
    automix: &AutomixController,
    automix_cfg: &mut AutomixConfig,
    reference_bpm: Option<f64>,
    analysis_pending: usize,
    font_scale: f32,
) -> Vec<BrowserAction> {
    let mut actions = Vec::new();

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
        .corner_radius(10.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            let avail_w = ui.available_width().max(600.0);
            let avail_h = ui.available_height().max(220.0);
            let sidebar_w = (244.0 * font_scale.max(1.0)).min(295.0);
            let right_w = (avail_w - sidebar_w - 8.0).max(320.0);

            ui.horizontal_top(|ui| {
                // LEFT SIDEBAR: Explicit top-down layout so sections stack cleanly
                ui.allocate_ui_with_layout(
                    Vec2::new(sidebar_w, avail_h),
                    Layout::top_down(Align::Min),
                    |ui| {
                        Frame::new()
                            .fill(BG_ELEVATED)
                            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                            .corner_radius(8.0)
                            .inner_margin(8.0)
                            .show(ui, |ui| {
                                let inner_w = sidebar_w - 16.0;
                                let inner_h = (avail_h - 16.0).max(180.0);
                                ui.set_width(inner_w);
                                ui.set_min_height(inner_h);
                                ui.set_max_height(inner_h);

                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    let lib_selected =
                                        ui_state.selection == BrowserSelection::Library;
                                    let hd_selected =
                                        ui_state.selection == BrowserSelection::HardDrive;

                                    // Clean Windows Explorer-style top row: Biblioteca + compact icon tools
                                    ui.horizontal(|ui| {
                                        let lib_resp = ui
                                            .add(
                                                Button::new(
                                                    RichText::new(format!(
                                                        "📚 Biblioteca ({})",
                                                        total_counts.0
                                                    ))
                                                    .size(scaled(13.5, font_scale))
                                                    .strong()
                                                    .color(if lib_selected {
                                                        Color32::WHITE
                                                    } else {
                                                        TEXT_PRIMARY
                                                    }),
                                                )
                                                .wrap_mode(TextWrapMode::Truncate)
                                                .fill(if lib_selected {
                                                    Color32::from_rgba_unmultiplied(
                                                        31, 168, 224, 52,
                                                    )
                                                } else {
                                                    Color32::TRANSPARENT
                                                })
                                                .frame(lib_selected),
                                            )
                                            .on_hover_text(format!(
                                                "{} faixas indexadas • {}✔ tocadas\nBotão direito: Reescanear, BPM ou Nova Sessão",
                                                total_counts.0, total_counts.1
                                            ));
                                        if lib_resp.clicked() {
                                            ui_state.selection = BrowserSelection::Library;
                                            actions.push(BrowserAction::SelectLibrary);
                                        }
                                        lib_resp.context_menu(|ui| {
                                            if ui.button("↻ Reescanear pastas salvas").clicked() {
                                                actions.push(BrowserAction::RescanFolders);
                                                ui.close();
                                            }
                                            if ui.button("♪ Analisar BPM pendentes").clicked() {
                                                actions.push(BrowserAction::AnalyzePendingBpms);
                                                ui.close();
                                            }
                                            ui.separator();
                                            if ui
                                                .button("✔ Nova Sessão (limpar já tocadas)")
                                                .clicked()
                                            {
                                                actions.push(BrowserAction::ResetSessionPlayed);
                                                ui.close();
                                            }
                                        });

                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(
                                                        Button::new(
                                                            RichText::new("↻")
                                                                .size(scaled(13.0, font_scale))
                                                                .color(TEXT_MUTED),
                                                        )
                                                        .frame(false)
                                                        .min_size(Vec2::new(22.0, 22.0)),
                                                    )
                                                    .on_hover_text("Atualizar pastas do HD")
                                                    .clicked()
                                                {
                                                    actions.push(BrowserAction::HdRefresh);
                                                }
                                                if ui
                                                    .add(
                                                        Button::new(
                                                            RichText::new("+")
                                                                .size(scaled(14.5, font_scale))
                                                                .strong()
                                                                .color(TEXT_MUTED),
                                                        )
                                                        .frame(false)
                                                        .min_size(Vec2::new(22.0, 22.0)),
                                                    )
                                                    .on_hover_text(
                                                        "Adicionar pasta de músicas à busca",
                                                    )
                                                    .clicked()
                                                {
                                                    actions.push(BrowserAction::AddMusicFolder);
                                                }
                                            },
                                        );
                                    });

                                    // Show tiny status line ONLY while actively scanning or analyzing BPM
                                    if analysis_pending > 0 {
                                        ui.label(
                                            RichText::new(format!(
                                                "Analisando BPM ({analysis_pending}...) "
                                            ))
                                            .size(scaled(11.5, font_scale))
                                            .color(TEXT_MUTED),
                                        );
                                    } else if let Some(status) = &ui_state.scan_status
                                        && (status.starts_with("Escaneando")
                                            || status.starts_with("Indexadas"))
                                    {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(status)
                                                    .size(scaled(11.5, font_scale))
                                                    .color(DECK_A),
                                            )
                                            .truncate(),
                                        );
                                    }

                                    ui.separator();

                                    // Clean Windows Explorer-style folder tree & playlists
                                    egui::ScrollArea::vertical()
                                        .id_salt("sidebar_tree_and_playlists")
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            ui.set_width((inner_w - 8.0).max(160.0));
                                            ui.spacing_mut().item_spacing.y = 2.0;

                                            // Quick Explorer folders (Músicas, Vídeos, Downloads, etc.)
                                            for sc in &hd.shortcuts {
                                                let active = hd_selected
                                                    && hd.current_dir.as_ref() == Some(&sc.path);
                                                let col =
                                                    if active { DECK_A } else { TEXT_PRIMARY };
                                                let resp = ui
                                                    .add(
                                                        Button::new(
                                                            RichText::new(format!("📁 {}", sc.name))
                                                                .size(scaled(13.0, font_scale))
                                                                .color(col),
                                                        )
                                                        .wrap_mode(TextWrapMode::Truncate)
                                                        .fill(if active {
                                                            Color32::from_rgba_unmultiplied(
                                                                31, 168, 224, 38,
                                                            )
                                                        } else {
                                                            Color32::TRANSPARENT
                                                        })
                                                        .frame(active),
                                                    )
                                                    .on_hover_text(format!(
                                                        "{}\nBotão direito: guardar pasta na busca",
                                                        display_path_string(&sc.path)
                                                    ));
                                                if resp.clicked() {
                                                    ui_state.selection =
                                                        BrowserSelection::HardDrive;
                                                    actions.push(BrowserAction::SelectHardDrive);
                                                    actions.push(BrowserAction::HdNavigate(
                                                        sc.path.clone(),
                                                    ));
                                                }
                                                resp.context_menu(|ui| {
                                                    if ui
                                                        .button("💾 Guardar pasta na busca (Cache)")
                                                        .clicked()
                                                    {
                                                        actions.push(BrowserAction::HdIndexFolder(
                                                            sc.path.clone(),
                                                        ));
                                                        ui.close();
                                                    }
                                                    if ui.button("📁 Abrir pasta").clicked() {
                                                        ui_state.selection =
                                                            BrowserSelection::HardDrive;
                                                        actions.push(BrowserAction::HdNavigate(
                                                            sc.path.clone(),
                                                        ));
                                                        ui.close();
                                                    }
                                                });
                                            }

                                            // Saved user folders as quick shortcuts
                                            for folder_str in music_folders {
                                                let fp = PathBuf::from(folder_str);
                                                if !fp.is_dir() {
                                                    continue;
                                                }
                                                let folder_name = fp
                                                    .file_name()
                                                    .and_then(|s| s.to_str())
                                                    .map(|s| s.to_string())
                                                    .unwrap_or_else(|| display_path_string(&fp));
                                                let active = hd_selected
                                                    && hd.current_dir.as_ref() == Some(&fp);
                                                let col =
                                                    if active { DECK_A } else { KEY_LOCK_GREEN };
                                                let resp = ui
                                                    .add(
                                                        Button::new(
                                                            RichText::new(format!(
                                                                "📁 {folder_name}"
                                                            ))
                                                            .size(scaled(13.0, font_scale))
                                                            .color(col),
                                                        )
                                                        .wrap_mode(TextWrapMode::Truncate)
                                                        .fill(if active {
                                                            Color32::from_rgba_unmultiplied(
                                                                31, 168, 224, 38,
                                                            )
                                                        } else {
                                                            Color32::TRANSPARENT
                                                        })
                                                        .frame(active),
                                                    )
                                                    .on_hover_text(format!(
                                                        "{}\n(Botão direito: reindexar ou remover da busca)",
                                                        display_path_string(&fp)
                                                    ));
                                                if resp.clicked() {
                                                    ui_state.selection =
                                                        BrowserSelection::HardDrive;
                                                    actions.push(BrowserAction::HdNavigate(
                                                        fp.clone(),
                                                    ));
                                                }
                                                resp.context_menu(|ui| {
                                                    if ui
                                                        .button("↻ Reindexar pasta na busca")
                                                        .clicked()
                                                    {
                                                        actions.push(BrowserAction::HdIndexFolder(
                                                            fp.clone(),
                                                        ));
                                                        ui.close();
                                                    }
                                                    if ui
                                                        .button(
                                                            RichText::new("✖ Remover da busca")
                                                                .color(WARN_RED),
                                                        )
                                                        .clicked()
                                                    {
                                                        actions.push(
                                                            BrowserAction::HdRemoveSavedFolder(
                                                                folder_str.clone(),
                                                            ),
                                                        );
                                                        ui.close();
                                                    }
                                                });
                                            }

                                            ui.add_space(4.0);

                                            // Expandable Drives & Folders tree
                                            for drive in &hd.drives {
                                                render_hd_tree_node(
                                                    ui,
                                                    drive,
                                                    0,
                                                    hd,
                                                    hd_selected,
                                                    font_scale,
                                                    &mut ui_state.selection,
                                                    &mut actions,
                                                );
                                            }

                                            ui.add_space(6.0);
                                            ui.separator();

                                            // PLAYLISTS section
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("PLAYLISTS")
                                                        .size(scaled(12.0, font_scale))
                                                        .strong()
                                                        .color(TEXT_MUTED),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .add(Button::new(
                                                                RichText::new("Importar").size(
                                                                    scaled(12.0, font_scale),
                                                                ),
                                                            ))
                                                            .on_hover_text(
                                                                "Importar playlist M3U / M3U8",
                                                            )
                                                            .clicked()
                                                        {
                                                            actions.push(BrowserAction::ImportM3u8);
                                                        }
                                                    },
                                                );
                                            });

                                            ui.horizontal(|ui| {
                                                let resp = ui.add(
                                                    TextEdit::singleline(
                                                        &mut ui_state.new_playlist_name,
                                                    )
                                                    .hint_text("Nova playlist...")
                                                    .desired_width((inner_w - 50.0).max(115.0)),
                                                );
                                                let enter = resp.lost_focus()
                                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                                if (ui
                                                    .add(
                                                        Button::new(
                                                            RichText::new("+")
                                                                .size(scaled(14.0, font_scale))
                                                                .strong(),
                                                        )
                                                        .min_size(Vec2::new(30.0, 26.0)),
                                                    )
                                                    .clicked()
                                                    || enter)
                                                    && !ui_state.new_playlist_name.trim().is_empty()
                                                {
                                                    let name = ui_state
                                                        .new_playlist_name
                                                        .trim()
                                                        .to_string();
                                                    ui_state.new_playlist_name.clear();
                                                    actions
                                                        .push(BrowserAction::CreatePlaylist(name));
                                                }
                                            });

                                            ui.add_space(4.0);

                                            for pl in playlists {
                                                let is_selected = ui_state.selection
                                                    == BrowserSelection::Playlist(pl.id);
                                                let is_auto = automix.is_active()
                                                    && automix.active_playlist_id == Some(pl.id);

                                                let mut finish_rename = false;
                                                let is_renaming = if let Some((ren_id, ren_buf)) =
                                                    &mut ui_state.renaming_playlist
                                                    && *ren_id == pl.id
                                                {
                                                    ui.horizontal(|ui| {
                                                        let r = ui.add(
                                                            TextEdit::singleline(ren_buf)
                                                                .desired_width(
                                                                    (inner_w - 58.0).max(105.0),
                                                                ),
                                                        );
                                                        let commit = ui.button("OK").clicked()
                                                            || (r.lost_focus()
                                                                && ui.input(|i| {
                                                                    i.key_pressed(egui::Key::Enter)
                                                                }));
                                                        if commit {
                                                            let n = ren_buf.trim().to_string();
                                                            if !n.is_empty() {
                                                                actions.push(
                                                                    BrowserAction::RenamePlaylist(
                                                                        pl.id, n,
                                                                    ),
                                                                );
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

                                                let prefix = if is_auto { "▶ " } else { "♪ " };
                                                let label = format!(
                                                    "{prefix}{} ({})",
                                                    pl.name, pl.track_count
                                                );
                                                let fill = if is_auto {
                                                    Color32::from_rgba_unmultiplied(
                                                        185, 104, 255, 62,
                                                    )
                                                } else if is_selected {
                                                    Color32::from_rgba_unmultiplied(0, 210, 255, 48)
                                                } else {
                                                    BG_PANEL
                                                };
                                                let stroke_col = if is_auto {
                                                    AUTOMIX_PURPLE
                                                } else if is_selected {
                                                    DECK_A
                                                } else {
                                                    BORDER_SUBTLE
                                                };
                                                if ui
                                                    .add(
                                                        Button::new(
                                                            RichText::new(label)
                                                                .size(scaled(13.0, font_scale))
                                                                .color(TEXT_PRIMARY),
                                                        )
                                                        .wrap_mode(TextWrapMode::Truncate)
                                                        .fill(fill)
                                                        .stroke(Stroke::new(1.0_f32, stroke_col))
                                                        .min_size(Vec2::new(
                                                            (inner_w - 10.0).max(150.0),
                                                            scaled(26.0, font_scale),
                                                        )),
                                                    )
                                                    .clicked()
                                                {
                                                    ui_state.selection =
                                                        BrowserSelection::Playlist(pl.id);
                                                    ui_state.target_playlist_id = Some(pl.id);
                                                    actions.push(BrowserAction::SelectPlaylist);
                                                }
                                            }

                                            // Selected playlist quick tools
                                            if let BrowserSelection::Playlist(pid) =
                                                ui_state.selection
                                                && let Some(pl) =
                                                    playlists.iter().find(|p| p.id == pid)
                                            {
                                                ui.add_space(4.0);
                                                ui.horizontal(|ui| {
                                                    if ui
                                                        .button(
                                                            RichText::new("Renomear")
                                                                .size(scaled(12.0, font_scale)),
                                                        )
                                                        .clicked()
                                                    {
                                                        ui_state.renaming_playlist =
                                                            Some((pl.id, pl.name.clone()));
                                                    }
                                                    if ui
                                                        .button(
                                                            RichText::new("Exportar")
                                                                .size(scaled(12.0, font_scale)),
                                                        )
                                                        .clicked()
                                                    {
                                                        actions
                                                            .push(BrowserAction::ExportM3u8(pl.id));
                                                    }
                                                    if ui
                                                        .button(
                                                            RichText::new("Excluir")
                                                                .size(scaled(12.0, font_scale))
                                                                .color(WARN_RED),
                                                        )
                                                        .clicked()
                                                    {
                                                        actions.push(BrowserAction::DeletePlaylist(
                                                            pl.id,
                                                        ));
                                                        ui_state.selection =
                                                            BrowserSelection::Library;
                                                    }
                                                });
                                            }
                                        });
                                });
                            });
                    },
                );

                ui.add_space(8.0);

                // RIGHT MAIN AREA
                ui.allocate_ui_with_layout(
                    Vec2::new(right_w, avail_h),
                    Layout::top_down(Align::Min),
                    |ui| match ui_state.selection {
                        BrowserSelection::Library => {
                            draw_library_area(
                                ui,
                                ui_state,
                                filter,
                                tracks,
                                playlists,
                                reference_bpm,
                                font_scale,
                                &mut actions,
                            );
                        }
                        BrowserSelection::HardDrive => {
                            draw_hd_area(
                                ui,
                                ui_state,
                                hd,
                                playlists,
                                font_scale,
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
                                font_scale,
                                &mut actions,
                            );
                        }
                    },
                );
            });
        });

    actions
}

#[allow(clippy::too_many_arguments)]
fn render_hd_tree_node(
    ui: &mut Ui,
    node: &HdFolderEntry,
    depth: usize,
    hd: &HdBrowserState,
    hd_selected: bool,
    font_scale: f32,
    selection: &mut BrowserSelection,
    actions: &mut Vec<BrowserAction>,
) {
    let is_expanded = hd.expanded_dirs.contains(&node.path);
    let is_current = hd_selected && hd.current_dir.as_ref() == Some(&node.path);

    ui.horizontal(|ui| {
        if depth > 0 {
            ui.add_space(depth as f32 * 13.0);
        }

        let arrow = if is_expanded { "🔽" } else { "▶" };
        if ui
            .add(
                Button::new(
                    RichText::new(arrow)
                        .size(scaled(11.5, font_scale))
                        .color(TEXT_MUTED),
                )
                .frame(false)
                .min_size(Vec2::new(20.0, 22.0)),
            )
            .clicked()
        {
            actions.push(BrowserAction::HdToggleExpand(node.path.clone()));
        }

        let icon = if depth == 0 {
            "💾"
        } else if is_expanded {
            "📂"
        } else {
            "📁"
        };
        let label_col = if is_current { DECK_A } else { TEXT_PRIMARY };
        let resp = ui
            .add(
                Button::new(
                    RichText::new(format!("{icon} {}", node.name))
                        .size(scaled(13.0, font_scale))
                        .color(label_col),
                )
                .wrap_mode(TextWrapMode::Truncate)
                .fill(if is_current {
                    Color32::from_rgba_unmultiplied(31, 168, 224, 38)
                } else {
                    Color32::TRANSPARENT
                })
                .frame(is_current),
            )
            .on_hover_text(format!(
                "{}\n(Botão direito: guardar pasta na busca)",
                display_path_string(&node.path)
            ));
        if resp.clicked() {
            *selection = BrowserSelection::HardDrive;
            actions.push(BrowserAction::HdNavigate(node.path.clone()));
        }
        resp.context_menu(|ui| {
            if ui
                .button("💾 Guardar pasta na busca (Cache)")
                .clicked()
            {
                actions.push(BrowserAction::HdIndexFolder(node.path.clone()));
                ui.close();
            }
            if ui.button("📁 Abrir pasta").clicked() {
                *selection = BrowserSelection::HardDrive;
                actions.push(BrowserAction::HdNavigate(node.path.clone()));
                ui.close();
            }
        });
    });

    if is_expanded
        && depth < 6
        && let Some(children) = hd.children_cache.get(&node.path)
    {
        for child in children {
            render_hd_tree_node(
                ui,
                child,
                depth + 1,
                hd,
                hd_selected,
                font_scale,
                selection,
                actions,
            );
        }
    }
}

fn draw_hd_area(
    ui: &mut Ui,
    ui_state: &mut BrowserUiState,
    hd: &mut HdBrowserState,
    playlists: &[PlaylistRecord],
    font_scale: f32,
    actions: &mut Vec<BrowserAction>,
) {
    // Path & navigation bar
    Frame::new()
        .fill(BG_ELEVATED)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(8.0)
        .inner_margin(Vec2::new(8.0, 5.0))
        .show(ui, |ui| {
            // Row 1: Navigation buttons + Breadcrumbs + Import Folder CTA
            ui.horizontal_wrapped(|ui| {
                let nav_sz = Vec2::new(34.0, scaled(26.0, font_scale));
                if ui
                    .add_enabled(
                        !hd.history_back.is_empty(),
                        Button::new(RichText::new("⬅").size(scaled(14.0, font_scale)).strong())
                            .min_size(nav_sz),
                    )
                    .on_hover_text("Voltar à pasta anterior")
                    .clicked()
                {
                    actions.push(BrowserAction::HdGoBack);
                }

                let can_up = hd
                    .current_dir
                    .as_ref()
                    .and_then(|p| p.parent())
                    .is_some();
                if ui
                    .add_enabled(
                        can_up,
                        Button::new(RichText::new("⬆").size(scaled(14.0, font_scale)).strong())
                            .min_size(nav_sz),
                    )
                    .on_hover_text("Subir um nível")
                    .clicked()
                {
                    actions.push(BrowserAction::HdGoUp);
                }

                if ui
                    .add(
                        Button::new(RichText::new("↻").size(scaled(14.5, font_scale)).strong())
                            .min_size(nav_sz),
                    )
                    .on_hover_text("Recarregar pasta atual")
                    .clicked()
                {
                    actions.push(BrowserAction::HdRefresh);
                }

                ui.separator();

                if let Some(cur_dir) = &hd.current_dir {
                    let crumbs = path_breadcrumbs(cur_dir);
                    let total = crumbs.len();
                    for (idx, (label, seg_path)) in crumbs.into_iter().enumerate() {
                        let is_last = idx + 1 == total;
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(label)
                                        .size(scaled(13.5, font_scale))
                                        .strong()
                                        .color(if is_last { DECK_A } else { TEXT_PRIMARY }),
                                )
                                .fill(if is_last {
                                    Color32::from_rgba_unmultiplied(0, 210, 255, 28)
                                } else {
                                    BG_PANEL
                                }),
                            )
                            .clicked()
                            && !is_last
                        {
                            actions.push(BrowserAction::HdNavigate(seg_path));
                        }
                        if !is_last {
                            ui.label(RichText::new("/").color(TEXT_MUTED));
                        }
                    }
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            hd.current_dir.is_some(),
                            Button::new(
                                RichText::new("+ Importar pasta p/ Biblioteca")
                                    .size(scaled(13.0, font_scale))
                                    .strong()
                                    .color(DARK_TEXT_ON_ACCENT),
                            )
                            .fill(DECK_A)
                            .min_size(Vec2::new(190.0, scaled(28.0, font_scale))),
                        )
                        .on_hover_text(
                            "Adiciona esta pasta e subpastas à Biblioteca com análise de BPM",
                        )
                        .clicked()
                    {
                        actions.push(BrowserAction::HdImportCurrentFolder);
                    }
                });
            });

            ui.add_space(4.0);

            // Row 2: Direct Path Edit + Folder Filter + Playlist Target
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Pasta:")
                        .size(scaled(13.5, font_scale))
                        .color(TEXT_MUTED),
                );
                let path_resp = ui.add(
                    TextEdit::singleline(&mut hd.path_input)
                        .hint_text(r"Ex.: C:\Users\seu_usuario\Music ou D:\Sets")
                        .desired_width(300.0),
                );
                let enter =
                    path_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui
                    .add(
                        Button::new(RichText::new("Ir").size(scaled(13.5, font_scale)).strong())
                            .min_size(Vec2::new(36.0, scaled(26.0, font_scale))),
                    )
                    .clicked()
                    || enter)
                    && !hd.path_input.trim().is_empty()
                {
                    actions.push(BrowserAction::HdNavigate(PathBuf::from(
                        hd.path_input.trim(),
                    )));
                }

                ui.separator();

                ui.add(
                    TextEdit::singleline(&mut hd.filter_query)
                        .hint_text("Filtrar nesta pasta...")
                        .desired_width(175.0),
                );
                if !hd.filter_query.is_empty() && ui.button("✖").clicked() {
                    hd.filter_query.clear();
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !playlists.is_empty() {
                        let target_name = playlists
                            .iter()
                            .find(|p| Some(p.id) == ui_state.target_playlist_id)
                            .map(|p| p.name.as_str())
                            .unwrap_or("Playlist");
                        egui::ComboBox::from_id_salt("hd_target_pl_combo")
                            .selected_text(format!("+PL: {target_name}"))
                            .width(126.0)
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
                        RichText::new(format!(
                            "{} pastas • {} músicas",
                            hd.subdirs.len(),
                            hd.audio_files.len()
                        ))
                        .size(scaled(13.0, font_scale))
                        .color(TEXT_MUTED),
                    );
                });
            });

            if let Some(err) = &hd.error {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(err)
                        .size(scaled(13.0, font_scale))
                        .color(WARN_RED),
                );
            }
        });

    ui.add_space(4.0);

    // Filter folder entries and audio files by tokens in filter_query
    let tokens: Vec<String> = hd
        .filter_query
        .split_whitespace()
        .map(|s| s.to_lowercase())
        .collect();

    let filtered_dirs: Vec<&HdFolderEntry> = hd
        .subdirs
        .iter()
        .filter(|d| {
            let n = d.name.to_lowercase();
            tokens.iter().all(|tok| n.contains(tok))
        })
        .collect();

    let filtered_files: Vec<&HdAudioFileEntry> = hd
        .audio_files
        .iter()
        .filter(|f| {
            if tokens.is_empty() {
                return true;
            }
            let hay_file = f.filename.to_lowercase();
            let hay_title = f
                .db_track
                .as_ref()
                .map(|t| t.title.to_lowercase())
                .unwrap_or_default();
            let hay_artist = f
                .db_track
                .as_ref()
                .map(|t| t.artist.to_lowercase())
                .unwrap_or_default();
            tokens
                .iter()
                .all(|tok| hay_file.contains(tok) || hay_title.contains(tok) || hay_artist.contains(tok))
        })
        .collect();

    let total_rows = filtered_dirs.len() + filtered_files.len();
    let target_pl = ui_state.target_playlist_id;
    let header_h = scaled(28.0, font_scale);
    let row_h = scaled(30.0, font_scale);

    TableBuilder::new(ui)
        .id_salt("hd_browser_table")
        .striped(true)
        .resizable(true)
        .sense(egui::Sense::click())
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::exact(scaled(38.0, font_scale))) // Tipo / ✔
        .column(Column::remainder().at_least(180.0)) // Nome / Título
        .column(Column::initial(150.0).at_least(85.0)) // Artista / Formato
        .column(Column::exact(scaled(64.0, font_scale))) // Tom
        .column(Column::exact(scaled(78.0, font_scale))) // Tempo / Tam.
        .column(Column::exact(scaled(168.0, font_scale))) // Ações (Preview + A + B + PL)
        .header(header_h, |mut header| {
            let hdr_sz = scaled(13.0, font_scale);
            header.col(|ui| {
                ui.label(RichText::new("✔").size(hdr_sz).strong().color(TEXT_MUTED));
            });
            header.col(|ui| {
                ui.label(
                    RichText::new("Nome / Título")
                        .size(hdr_sz)
                        .strong()
                        .color(TEXT_MUTED),
                );
            });
            header.col(|ui| {
                ui.label(
                    RichText::new("Artista / Formato")
                        .size(hdr_sz)
                        .strong()
                        .color(TEXT_MUTED),
                );
            });
            header.col(|ui| {
                ui.label(RichText::new("Tom").size(hdr_sz).strong().color(TEXT_MUTED));
            });
            header.col(|ui| {
                ui.label(
                    RichText::new("Tempo / Tam.")
                        .size(hdr_sz)
                        .strong()
                        .color(TEXT_MUTED),
                );
            });
            header.col(|ui| {
                ui.label(
                    RichText::new("Preview / Carregar")
                        .size(hdr_sz)
                        .strong()
                        .color(TEXT_MUTED),
                );
            });
        })
        .body(|body| {
            body.rows(row_h, total_rows, |mut row| {
                let idx = row.index();
                let item_sz = scaled(14.0, font_scale);
                let meta_sz = scaled(13.0, font_scale);
                let btn_h = scaled(24.0, font_scale);
                let mut action_btn_clicked = false;
                let mut label_dbl_clicked = false;

                if idx < filtered_dirs.len() {
                    let folder = filtered_dirs[idx];
                    row.col(|ui| {
                        ui.label(RichText::new("📁").size(item_sz).color(DECK_A));
                    });
                    row.col(|ui| {
                        let resp = ui
                            .add(
                                Button::new(
                                    RichText::new(&folder.name)
                                        .size(item_sz)
                                        .strong()
                                        .color(TEXT_PRIMARY),
                                )
                                .wrap_mode(TextWrapMode::Truncate)
                                .frame(false),
                            )
                            .on_hover_text(format!(
                                "{}\n(Botão direito: guardar pasta na busca)",
                                display_path_string(&folder.path)
                            ));
                        if resp.clicked() {
                            action_btn_clicked = true;
                            actions.push(BrowserAction::HdNavigate(folder.path.clone()));
                        }
                        resp.context_menu(|ui| {
                            if ui.button("💾 Guardar pasta na busca (Cache)").clicked() {
                                actions.push(BrowserAction::HdIndexFolder(folder.path.clone()));
                                ui.close();
                            }
                            if ui.button("📁 Abrir pasta").clicked() {
                                actions.push(BrowserAction::HdNavigate(folder.path.clone()));
                                ui.close();
                            }
                        });
                    });
                    row.col(|ui| {
                        ui.label(RichText::new("Pasta").size(meta_sz).color(TEXT_MUTED));
                    });
                    row.col(|ui| {
                        ui.label(RichText::new("—").size(meta_sz).color(TEXT_MUTED));
                    });
                    row.col(|ui| {
                        ui.label(RichText::new("—").size(meta_sz).color(TEXT_MUTED));
                    });
                    row.col(|ui| {
                        if ui
                            .add(
                                Button::new(
                                    RichText::new("Abrir").size(scaled(13.0, font_scale)).strong(),
                                )
                                .min_size(Vec2::new(78.0, btn_h)),
                            )
                            .clicked()
                        {
                            action_btn_clicked = true;
                            actions.push(BrowserAction::HdNavigate(folder.path.clone()));
                        }
                    });
                    let row_resp = row.response();
                    if !action_btn_clicked && row_resp.double_clicked() {
                        actions.push(BrowserAction::HdNavigate(folder.path.clone()));
                    }
                    row_resp.context_menu(|ui| {
                        if ui.button("💾 Guardar pasta na busca (Cache)").clicked() {
                            actions.push(BrowserAction::HdIndexFolder(folder.path.clone()));
                            ui.close();
                        }
                        if ui.button("📁 Abrir pasta").clicked() {
                            actions.push(BrowserAction::HdNavigate(folder.path.clone()));
                            ui.close();
                        }
                    });
                } else {
                    let file = filtered_files[idx - filtered_dirs.len()];
                    let played_today = file
                        .db_track
                        .as_ref()
                        .is_some_and(|t| t.played_in_session);
                    let play_count = file.db_track.as_ref().map(|t| t.play_count).unwrap_or(0);
                    let used_before = !played_today && play_count > 0;
                    let title = file
                        .db_track
                        .as_ref()
                        .filter(|t| !t.title.is_empty())
                        .map(|t| t.title.as_str())
                        .unwrap_or(&file.stem);

                    row.col(|ui| {
                        if played_today {
                            ui.label(RichText::new("✔").size(item_sz).strong().color(KEY_LOCK_GREEN))
                                .on_hover_text("Tocada hoje");
                        } else if used_before {
                            ui.label(RichText::new("●").size(item_sz).strong().color(WARN_AMBER))
                                .on_hover_text(format!("Já usada em outros dias ({play_count}x) — ainda não tocada hoje"));
                        } else if file.is_video {
                            ui.label(RichText::new("▶").size(meta_sz).strong().color(TEXT_MUTED))
                                .on_hover_text("Vídeo — nunca tocado");
                        } else {
                            ui.label(RichText::new("♪").size(meta_sz).color(TEXT_MUTED))
                                .on_hover_text("Nunca foi tocada");
                        }
                    });

                    row.col(|ui| {
                        let col = if played_today {
                            KEY_LOCK_GREEN
                        } else if used_before {
                            WARN_AMBER
                        } else {
                            TEXT_MUTED
                        };
                        let display_title = if file.is_video {
                            format!("[VID] {title}")
                        } else {
                            title.to_string()
                        };
                        let resp = ui
                            .add(
                                egui::Label::new(
                                    RichText::new(display_title).size(item_sz).color(col),
                                )
                                .truncate()
                                .sense(egui::Sense::click()),
                            )
                            .on_hover_text(format!(
                                "{}\nDuplo clique: carregar no deck livre / parado",
                                display_path_string(&file.path)
                            ));
                        if resp.double_clicked() {
                            label_dbl_clicked = true;
                        }
                    });

                    row.col(|ui| {
                        let artist_or_fmt = file
                            .db_track
                            .as_ref()
                            .filter(|t| !t.artist.is_empty())
                            .map(|t| t.artist.as_str())
                            .unwrap_or(&file.ext_upper);
                        let resp = ui.add(
                            egui::Label::new(
                                RichText::new(artist_or_fmt)
                                    .size(meta_sz)
                                    .color(TEXT_SECONDARY),
                            )
                            .truncate()
                            .sense(egui::Sense::click()),
                        );
                        if resp.double_clicked() {
                            label_dbl_clicked = true;
                        }
                    });

                    row.col(|ui| {
                        let key_txt = file
                            .db_track
                            .as_ref()
                            .and_then(|t| t.saved_pitch_semitones)
                            .map(|st| format!("{st:+.1}st"))
                            .unwrap_or_else(|| "—".to_string());
                        let key_col = if key_txt == "—" { TEXT_MUTED } else { DECK_A };
                        ui.label(
                            RichText::new(key_txt)
                                .monospace()
                                .size(meta_sz)
                                .color(key_col),
                        );
                    });

                    row.col(|ui| {
                        let dur_or_sz = file
                            .db_track
                            .as_ref()
                            .filter(|t| t.duration_secs > 0.0)
                            .map(|t| format_time(t.duration_secs))
                            .unwrap_or_else(|| format_file_size(file.size_bytes));
                        ui.label(
                            RichText::new(dur_or_sz)
                                .monospace()
                                .size(meta_sz)
                                .color(TEXT_MUTED),
                        );
                    });

                    row.col(|ui| {
                        ui.horizontal(|ui| {
                            let is_vid = is_supported_video_ext(&file.path);
                            let prv_ico = if is_vid { "🎬" } else { "🎧" };
                            let prv_tip = if is_vid {
                                "Preview de Vídeo (janela separada sem interromper o telão)"
                            } else {
                                "Preview no fone (sem mexer nos decks)"
                            };
                            if ui
                                .add(
                                    Button::new(
                                        RichText::new(prv_ico)
                                            .size(scaled(12.5, font_scale))
                                            .color(DECK_B),
                                    )
                                    .min_size(Vec2::new(28.0, btn_h)),
                                )
                                .on_hover_text(prv_tip)
                                .clicked()
                            {
                                action_btn_clicked = true;
                                actions.push(BrowserAction::HdPreviewFile {
                                    path: file.path.clone(),
                                });
                            }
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
                                .on_hover_text("Carregar diretamente no Deck A")
                                .clicked()
                            {
                                action_btn_clicked = true;
                                actions.push(BrowserAction::HdLoadFile {
                                    deck: DeckId::A,
                                    path: file.path.clone(),
                                });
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
                                .on_hover_text("Carregar diretamente no Deck B")
                                .clicked()
                            {
                                action_btn_clicked = true;
                                actions.push(BrowserAction::HdLoadFile {
                                    deck: DeckId::B,
                                    path: file.path.clone(),
                                });
                            }
                            if let Some(pid) = target_pl
                                && ui
                                    .add(
                                        Button::new(
                                            RichText::new("+PL").size(scaled(12.0, font_scale)),
                                        )
                                        .min_size(Vec2::new(36.0, btn_h)),
                                    )
                                    .on_hover_text("Adicionar à playlist selecionada")
                                    .clicked()
                            {
                                action_btn_clicked = true;
                                actions.push(BrowserAction::HdAddFileToPlaylist {
                                    playlist_id: pid,
                                    path: file.path.clone(),
                                });
                            }
                        });
                    });

                    if !action_btn_clicked && (label_dbl_clicked || row.response().double_clicked())
                    {
                        actions.push(BrowserAction::HdLoadFileAuto {
                            path: file.path.clone(),
                        });
                    }
                }
            });
        });
}

#[allow(clippy::too_many_arguments)]
fn draw_library_area(
    ui: &mut Ui,
    ui_state: &mut BrowserUiState,
    filter: &mut SearchFilter,
    tracks: &[TrackRecord],
    playlists: &[PlaylistRecord],
    _reference_bpm: Option<f64>,
    font_scale: f32,
    actions: &mut Vec<BrowserAction>,
) {
    // Search & Playback Filters toolbar
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("🔍 Buscar:")
                .size(scaled(13.0, font_scale))
                .strong()
                .color(TEXT_MUTED),
        );
        let search_resp = ui.add(
            TextEdit::singleline(&mut filter.query)
                .hint_text("Título, artista, pasta, nota... (Ctrl+F)")
                .desired_width(240.0),
        );
        if ui_state.focus_search_requested {
            search_resp.request_focus();
            ui_state.focus_search_requested = false;
        }
        if search_resp.changed() {
            actions.push(BrowserAction::SearchChanged);
        }
        if !filter.query.is_empty() && ui.button("✖").clicked() {
            filter.query.clear();
            actions.push(BrowserAction::SearchChanged);
        }

        ui.separator();

        for (pf, label) in [
            (PlayedFilter::All, "Todas"),
            (PlayedFilter::Unplayed, "Não tocadas"),
            (PlayedFilter::Played, "Tocadas ✔"),
        ] {
            let selected = filter.played_filter == pf;
            if ui
                .selectable_label(
                    selected,
                    RichText::new(label).size(scaled(12.5, font_scale)),
                )
                .clicked()
                && !selected
            {
                filter.played_filter = pf;
                actions.push(BrowserAction::SearchChanged);
            }
        }

        // Filter: Quality 4+ stars
        let q4_active = filter.min_quality >= 4;
        if ui
            .add(
                Button::new(
                    RichText::new("★ 4+")
                        .size(scaled(12.0, font_scale))
                        .color(if q4_active { DARK_TEXT_ON_ACCENT } else { WARN_AMBER }),
                )
                .fill(if q4_active { WARN_AMBER } else { BG_ELEVATED }),
            )
            .on_hover_text("Mostrar apenas playbacks qualificados como Ótima/Estúdio (4★ ou 5★)")
            .clicked()
        {
            filter.min_quality = if q4_active { 0 } else { 4 };
            actions.push(BrowserAction::SearchChanged);
        }

        // Filter: Saved Key only
        let key_active = filter.only_saved_key;
        if ui
            .add(
                Button::new(
                    RichText::new("Tom Salvo")
                        .size(scaled(12.0, font_scale))
                        .color(if key_active { DARK_TEXT_ON_ACCENT } else { DECK_A }),
                )
                .fill(if key_active { DECK_A } else { BG_ELEVATED }),
            )
            .on_hover_text("Mostrar apenas playbacks com tonalidade salva")
            .clicked()
        {
            filter.only_saved_key = !key_active;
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
                    .size(scaled(12.5, font_scale))
                    .color(TEXT_MUTED),
            );
        });
    });

    ui.add_space(4.0);

    let target_pl = ui_state.target_playlist_id;
    let header_h = scaled(28.0, font_scale);
    let row_h = scaled(30.0, font_scale);

    TableBuilder::new(ui)
        .id_salt("library_tracks_table")
        .striped(true)
        .resizable(true)
        .sense(egui::Sense::click())
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::exact(scaled(34.0, font_scale))) // Preview 🎧/🎬
        .column(Column::exact(scaled(28.0, font_scale))) // Played ✔
        .column(Column::remainder().at_least(170.0)) // Title + Artist + Note
        .column(Column::exact(scaled(64.0, font_scale))) // Tom Salvo
        .column(Column::exact(scaled(122.0, font_scale))) // Qualidade ★
        .column(Column::exact(scaled(46.0, font_scale))) // Tocadas
        .column(Column::exact(scaled(54.0, font_scale))) // LUFS
        .column(Column::exact(scaled(54.0, font_scale))) // Duração
        .column(Column::exact(scaled(122.0, font_scale))) // Ações
        .header(header_h, |mut header| {
            let hdr_sz = scaled(12.5, font_scale);
            header.col(|ui| {
                ui.label(RichText::new("🎧").size(hdr_sz).color(DECK_B));
            });
            header.col(|ui| {
                ui.label(RichText::new("✔").size(hdr_sz).strong().color(TEXT_MUTED));
            });
            header.col(|ui| {
                if sort_header_btn(ui, "Título / Playback", SortColumn::Title, filter, font_scale) {
                    actions.push(BrowserAction::SearchChanged);
                }
            });
            header.col(|ui| {
                if sort_header_btn(ui, "Tom", SortColumn::SavedKey, filter, font_scale) {
                    actions.push(BrowserAction::SearchChanged);
                }
            });
            header.col(|ui| {
                if sort_header_btn(ui, "Qualidade", SortColumn::Quality, filter, font_scale) {
                    actions.push(BrowserAction::SearchChanged);
                }
            });
            header.col(|ui| {
                if sort_header_btn(ui, "Toc.", SortColumn::PlayCount, filter, font_scale) {
                    actions.push(BrowserAction::SearchChanged);
                }
            });
            header.col(|ui| {
                if sort_header_btn(ui, "LUFS", SortColumn::Lufs, filter, font_scale) {
                    actions.push(BrowserAction::SearchChanged);
                }
            });
            header.col(|ui| {
                if sort_header_btn(ui, "Tempo", SortColumn::Duration, filter, font_scale) {
                    actions.push(BrowserAction::SearchChanged);
                }
            });
            header.col(|ui| {
                ui.label(
                    RichText::new("Carregar")
                        .size(hdr_sz)
                        .strong()
                        .color(TEXT_MUTED),
                );
            });
        })
        .body(|body| {
            body.rows(row_h, tracks.len(), |mut row| {
                let track = &tracks[row.index()];
                let is_video = is_supported_video_ext(Path::new(&track.path));
                let used_before = !track.played_in_session && track.play_count > 0;
                let text_col = if track.played_in_session {
                    KEY_LOCK_GREEN
                } else if used_before {
                    WARN_AMBER
                } else {
                    TEXT_MUTED
                };
                let item_sz = scaled(13.5, font_scale);
                let meta_sz = scaled(12.5, font_scale);
                let btn_h = scaled(23.0, font_scale);
                let mut action_btn_clicked = false;
                let mut label_dbl_clicked = false;

                // Preview 🎧 / 🎬
                row.col(|ui| {
                    let ico = if is_video { "🎬" } else { "🎧" };
                    let tip = if is_video {
                        "Preview de Vídeo (janela separada sem interromper o telão)"
                    } else {
                        "Pré-escuta no fone (sem mexer nos decks)"
                    };
                    if ui
                        .add(
                            Button::new(RichText::new(ico).size(scaled(12.5, font_scale)).color(DECK_B))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .min_size(Vec2::new(26.0, btn_h)),
                        )
                        .on_hover_text(tip)
                        .clicked()
                    {
                        action_btn_clicked = true;
                        actions.push(BrowserAction::PreviewTrack {
                            track: Box::new(track.clone()),
                        });
                    }
                });

                // Status: Verde = hoje, Amarelo = usada em outro dia, Cinza = nunca usada
                row.col(|ui| {
                    let (badge, col, tip) = if track.played_in_session {
                        ("✔", KEY_LOCK_GREEN, "Tocada hoje".to_string())
                    } else if used_before {
                        (
                            "●",
                            WARN_AMBER,
                            format!("Já usada em outros dias ({}x) — ainda não tocada hoje", track.play_count),
                        )
                    } else if is_video {
                        ("▶", TEXT_MUTED, "Vídeo — nunca tocado".to_string())
                    } else {
                        ("♪", TEXT_MUTED, "Nunca foi tocada".to_string())
                    };
                    ui.label(RichText::new(badge).size(item_sz).strong().color(col))
                        .on_hover_text(tip);
                });

                // Title + Artist + Stage Note indicator
                row.col(|ui| {
                    let mut display = if is_video {
                        format!("[VID] {}", track.title)
                    } else {
                        track.title.clone()
                    };
                    if !track.artist.is_empty() {
                        display.push_str(&format!(" — {}", track.artist));
                    }
                    if !track.stage_note.is_empty() {
                        display.push_str(&format!("  [● {}]", track.stage_note));
                    }
                    let r = ui
                        .add(
                            egui::Label::new(
                                RichText::new(display).size(item_sz).color(text_col),
                            )
                            .truncate()
                            .sense(egui::Sense::click()),
                        )
                        .on_hover_text(format!(
                            "{}\nDuplo clique: carregar no deck livre",
                            display_path_string(Path::new(&track.path))
                        ));
                    if r.double_clicked() {
                        label_dbl_clicked = true;
                    }
                });

                // Saved Key (Tom Salvo)
                row.col(|ui| {
                    if let Some(st) = track.saved_pitch_semitones {
                        let col = if st.abs() < 0.05 {
                            TEXT_SECONDARY
                        } else if st > 0.0 {
                            DECK_B
                        } else {
                            DECK_A
                        };
                        ui.label(
                            RichText::new(format!("{st:+.1} st"))
                                .monospace()
                                .strong()
                                .size(meta_sz)
                                .color(col),
                        );
                    } else {
                        ui.label(RichText::new("—").size(meta_sz).color(TEXT_MUTED));
                    }
                });

                // Quality stars (clickable directly in the library!)
                row.col(|ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let cur_q = track.quality_rating;
                        for star in 1..=5u8 {
                            let lit = star <= cur_q;
                            let star_col = if lit {
                                WARN_AMBER
                            } else {
                                Color32::from_rgb(56, 65, 82)
                            };
                            if ui
                                .add(
                                    Button::new(
                                        RichText::new("★")
                                            .size(scaled(12.0, font_scale))
                                            .color(star_col),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::NONE)
                                    .min_size(Vec2::new(13.0, 18.0)),
                                )
                                .on_hover_text(format!(
                                    "Definir qualidade: {star}★ ({})",
                                    TrackRecord::quality_label(star)
                                ))
                                .clicked()
                            {
                                action_btn_clicked = true;
                                let next_q = if cur_q == star { 0 } else { star };
                                actions.push(BrowserAction::SetTrackQuality {
                                    track_id: track.id,
                                    rating: next_q,
                                });
                            }
                        }
                        if cur_q > 0 {
                            ui.add_space(3.0);
                            let lbl_col = match cur_q {
                                5 => KEY_LOCK_GREEN,
                                4 => WARN_AMBER,
                                3 => TEXT_SECONDARY,
                                _ => WARN_RED,
                            };
                            ui.label(
                                RichText::new(TrackRecord::quality_label(cur_q))
                                    .size(scaled(10.0, font_scale))
                                    .color(lbl_col),
                            );
                        }
                    });
                });

                // Play count
                row.col(|ui| {
                    let pc_col = if track.play_count > 0 {
                        TEXT_PRIMARY
                    } else {
                        TEXT_MUTED
                    };
                    ui.label(
                        RichText::new(format!("{}x", track.play_count))
                            .monospace()
                            .size(meta_sz)
                            .color(pc_col),
                    );
                });

                // Integrated LUFS
                row.col(|ui| {
                    if let Some(lufs) = track.lufs_integrated {
                        let col = if lufs >= -9.0 {
                            WARN_AMBER
                        } else if lufs <= -19.0 {
                            DECK_B
                        } else {
                            KEY_LOCK_GREEN
                        };
                        ui.label(
                            RichText::new(format!("{lufs:.1}"))
                                .monospace()
                                .size(meta_sz)
                                .color(col),
                        );
                    } else {
                        ui.label(RichText::new("—").size(meta_sz).color(TEXT_MUTED));
                    }
                });

                // Duration
                row.col(|ui| {
                    ui.label(
                        RichText::new(format_time(track.duration_secs))
                            .monospace()
                            .size(meta_sz)
                            .color(TEXT_MUTED),
                    );
                });

                // Actions: A / B / +PL
                row.col(|ui| {
                    ui.horizontal(|ui| {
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
                            .on_hover_text("Carregar no Deck A")
                            .clicked()
                        {
                            action_btn_clicked = true;
                            actions.push(BrowserAction::LoadTrack {
                                deck: DeckId::A,
                                track: Box::new(track.clone()),
                            });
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
                            .on_hover_text("Carregar no Deck B")
                            .clicked()
                        {
                            action_btn_clicked = true;
                            actions.push(BrowserAction::LoadTrack {
                                deck: DeckId::B,
                                track: Box::new(track.clone()),
                            });
                        }
                        if let Some(pid) = target_pl
                            && ui
                                .add(
                                    Button::new(
                                        RichText::new("+PL").size(scaled(11.5, font_scale)),
                                    )
                                    .min_size(Vec2::new(34.0, btn_h)),
                                )
                                .on_hover_text("Adicionar à playlist selecionada")
                                .clicked()
                        {
                            action_btn_clicked = true;
                            actions.push(BrowserAction::AddToPlaylist {
                                playlist_id: pid,
                                track_id: track.id,
                            });
                        }
                    });
                });

                if !action_btn_clicked && (label_dbl_clicked || row.response().double_clicked()) {
                    actions.push(BrowserAction::LoadTrackAuto {
                        track: Box::new(track.clone()),
                    });
                }
            });
        });
}

fn sort_header_btn(
    ui: &mut Ui,
    label: &str,
    col: SortColumn,
    filter: &mut SearchFilter,
    font_scale: f32,
) -> bool {
    let active = filter.sort_col == col;
    let arrow = if active {
        if filter.sort_asc { " 🔼" } else { " 🔽" }
    } else {
        ""
    };
    let text = format!("{label}{arrow}");
    let rich = if active {
        RichText::new(text)
            .size(scaled(13.0, font_scale))
            .strong()
            .color(DECK_A)
    } else {
        RichText::new(text)
            .size(scaled(13.0, font_scale))
            .strong()
            .color(TEXT_MUTED)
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

#[allow(clippy::too_many_arguments)]
fn draw_playlist_area(
    ui: &mut Ui,
    playlist_id: i64,
    playlist_name: &str,
    entries: &[PlaylistEntry],
    automix: &AutomixController,
    cfg: &mut AutomixConfig,
    font_scale: f32,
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
        .corner_radius(8.0)
        .inner_margin(Vec2::new(8.0, 6.0))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("Playlist: {playlist_name} ({})", entries.len()))
                        .size(scaled(15.0, font_scale))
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
                    Color32::from_rgb(76, 46, 98)
                };
                if ui
                    .add_enabled(
                        !entries.is_empty(),
                        Button::new(
                            RichText::new(auto_label)
                                .size(scaled(13.0, font_scale))
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(auto_fill),
                    )
                    .clicked()
                {
                    actions.push(BrowserAction::ToggleAutomix(playlist_id));
                }

                if ui
                    .add_enabled(
                        is_this_automix,
                        Button::new(RichText::new("⏭ Mix Agora").size(scaled(13.0, font_scale))),
                    )
                    .on_hover_text("Inicia a transição imediata para a próxima música")
                    .clicked()
                {
                    actions.push(BrowserAction::AutomixMixNow);
                }

                ui.separator();

                ui.label(
                    RichText::new("Crossfade:")
                        .size(scaled(13.0, font_scale))
                        .color(TEXT_MUTED),
                );
                ui.spacing_mut().slider_width = 76.0;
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
                    if ui
                        .button(RichText::new("Limpar").size(scaled(12.5, font_scale)))
                        .clicked()
                    {
                        actions.push(BrowserAction::ClearPlaylist(playlist_id));
                    }
                    if ui
                        .button(RichText::new("🔀 Embaralhar").size(scaled(12.5, font_scale)))
                        .clicked()
                    {
                        actions.push(BrowserAction::ShufflePlaylist(playlist_id));
                    }
                });
            });

            if is_this_automix {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("Status Automix: {}", automix.status_text()))
                        .size(scaled(13.0, font_scale))
                        .strong()
                        .color(AUTOMIX_PURPLE),
                );
            }
        });

    ui.add_space(4.0);

    let len = entries.len();
    let header_h = scaled(28.0, font_scale);
    let row_h = scaled(30.0, font_scale);

    TableBuilder::new(ui)
        .id_salt("playlist_items_table")
        .striped(true)
        .resizable(true)
        .sense(egui::Sense::click())
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::exact(scaled(34.0, font_scale))) // #
        .column(Column::exact(scaled(36.0, font_scale))) // ✔
        .column(Column::remainder().at_least(165.0)) // Title
        .column(Column::initial(150.0).at_least(85.0)) // Artist
        .column(Column::exact(scaled(66.0, font_scale))) // BPM
        .column(Column::exact(scaled(62.0, font_scale))) // Duration
        .column(Column::exact(scaled(168.0, font_scale))) // Actions
        .header(header_h, |mut header| {
            let hdr_sz = scaled(13.0, font_scale);
            header.col(|ui| {
                ui.label(RichText::new("#").size(hdr_sz).strong().color(TEXT_MUTED));
            });
            header.col(|ui| {
                ui.label(RichText::new("✔").size(hdr_sz).strong().color(TEXT_MUTED));
            });
            header.col(|ui| {
                ui.label(
                    RichText::new("Título")
                        .size(hdr_sz)
                        .strong()
                        .color(TEXT_MUTED),
                );
            });
            header.col(|ui| {
                ui.label(
                    RichText::new("Artista")
                        .size(hdr_sz)
                        .strong()
                        .color(TEXT_MUTED),
                );
            });
            header.col(|ui| {
                ui.label(RichText::new("BPM").size(hdr_sz).strong().color(TEXT_MUTED));
            });
            header.col(|ui| {
                ui.label(
                    RichText::new("Duração")
                        .size(hdr_sz)
                        .strong()
                        .color(TEXT_MUTED),
                );
            });
            header.col(|ui| {
                ui.label(
                    RichText::new("Ordem / Decks")
                        .size(hdr_sz)
                        .strong()
                        .color(TEXT_MUTED),
                );
            });
        })
        .body(|body| {
            body.rows(row_h, len, |mut row| {
                let idx = row.index();
                let entry = &entries[idx];
                let track = &entry.track;
                let is_video = is_supported_video_ext(Path::new(&track.path));
                let is_current = is_this_automix && automix.current_queue_index == Some(idx);
                let used_before = !track.played_in_session && track.play_count > 0;

                let row_col = if is_current {
                    AUTOMIX_PURPLE
                } else if track.played_in_session {
                    KEY_LOCK_GREEN
                } else if used_before {
                    WARN_AMBER
                } else {
                    TEXT_MUTED
                };
                let item_sz = scaled(14.5, font_scale);
                let meta_sz = scaled(13.5, font_scale);
                let btn_h = scaled(24.0, font_scale);
                let mut action_btn_clicked = false;
                let mut label_dbl_clicked = false;

                row.col(|ui| {
                    ui.label(
                        RichText::new(format!("{}", idx + 1))
                            .size(meta_sz)
                            .color(TEXT_MUTED),
                    );
                });

                row.col(|ui| {
                    let (badge, col, tip) = if track.played_in_session {
                        ("✔", KEY_LOCK_GREEN, "Tocada hoje".to_string())
                    } else if used_before {
                        (
                            "●",
                            WARN_AMBER,
                            format!("Já usada em outros dias ({}x) — ainda não tocada hoje", track.play_count),
                        )
                    } else if is_video {
                        ("▶", TEXT_MUTED, "Vídeo — nunca tocado".to_string())
                    } else {
                        ("♪", TEXT_MUTED, "Nunca foi tocada".to_string())
                    };
                    ui.label(RichText::new(badge).size(item_sz).strong().color(col))
                        .on_hover_text(tip);
                });

                row.col(|ui| {
                    let prefix = if is_current {
                        "▶ "
                    } else if is_video {
                        "[VID] "
                    } else {
                        ""
                    };
                    let r = ui
                        .add(
                            egui::Label::new(
                                RichText::new(format!("{prefix}{}", track.title))
                                    .size(item_sz)
                                    .color(row_col),
                            )
                            .truncate()
                            .sense(egui::Sense::click()),
                        )
                        .on_hover_text("Duplo clique: carregar no deck livre");
                    if r.double_clicked() {
                        label_dbl_clicked = true;
                    }
                });

                row.col(|ui| {
                    let r = ui.add(
                        egui::Label::new(
                            RichText::new(&track.artist)
                                .size(meta_sz)
                                .color(TEXT_SECONDARY),
                        )
                        .truncate()
                        .sense(egui::Sense::click()),
                    );
                    if r.double_clicked() {
                        label_dbl_clicked = true;
                    }
                });

                row.col(|ui| {
                    let bpm_txt = track
                        .bpm
                        .map(|b| format!("{b:.1}"))
                        .unwrap_or_else(|| "...".to_string());
                    ui.label(
                        RichText::new(bpm_txt)
                            .monospace()
                            .size(meta_sz)
                            .color(TEXT_PRIMARY),
                    );
                });

                row.col(|ui| {
                    ui.label(
                        RichText::new(format_time(track.duration_secs))
                            .monospace()
                            .size(meta_sz)
                            .color(TEXT_MUTED),
                    );
                });

                row.col(|ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                idx > 0,
                                Button::new(RichText::new("⬆").size(meta_sz))
                                    .min_size(Vec2::new(24.0, btn_h)),
                            )
                            .clicked()
                        {
                            action_btn_clicked = true;
                            actions.push(BrowserAction::MovePlaylistItem {
                                playlist_id,
                                from_idx: idx,
                                to_idx: idx - 1,
                            });
                        }
                        if ui
                            .add_enabled(
                                idx + 1 < len,
                                Button::new(RichText::new("⬇").size(meta_sz))
                                    .min_size(Vec2::new(24.0, btn_h)),
                            )
                            .clicked()
                        {
                            action_btn_clicked = true;
                            actions.push(BrowserAction::MovePlaylistItem {
                                playlist_id,
                                from_idx: idx,
                                to_idx: idx + 1,
                            });
                        }
                        if ui
                            .add(
                                Button::new(
                                    RichText::new("A")
                                        .size(scaled(13.0, font_scale))
                                        .strong()
                                        .color(DECK_A),
                                )
                                .min_size(Vec2::new(26.0, btn_h)),
                            )
                            .clicked()
                        {
                            action_btn_clicked = true;
                            actions.push(BrowserAction::LoadTrack {
                                deck: DeckId::A,
                                track: Box::new(track.clone()),
                            });
                        }
                        if ui
                            .add(
                                Button::new(
                                    RichText::new("B")
                                        .size(scaled(13.0, font_scale))
                                        .strong()
                                        .color(DECK_B),
                                )
                                .min_size(Vec2::new(26.0, btn_h)),
                            )
                            .clicked()
                        {
                            action_btn_clicked = true;
                            actions.push(BrowserAction::LoadTrack {
                                deck: DeckId::B,
                                track: Box::new(track.clone()),
                            });
                        }
                        if ui
                            .add(
                                Button::new(
                                    RichText::new("✖").size(meta_sz).color(WARN_RED),
                                )
                                .min_size(Vec2::new(24.0, btn_h)),
                            )
                            .clicked()
                        {
                            action_btn_clicked = true;
                            actions.push(BrowserAction::RemovePlaylistItem(entry.item_id));
                        }
                    });
                });

                if !action_btn_clicked && (label_dbl_clicked || row.response().double_clicked()) {
                    actions.push(BrowserAction::LoadTrackAuto {
                        track: Box::new(track.clone()),
                    });
                }
            });
        });
}
