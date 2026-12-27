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
    AUTOMIX_PURPLE, BG_ELEVATED, BG_PANEL, BORDER_SUBTLE, DARK_TEXT_ON_ACCENT, DECK_A,
    KEY_LOCK_GREEN, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WARN_AMBER, WARN_RED, format_time,
    scaled, slider_reset_on_double_click,
};
use egui::{
    Align, Button, Color32, CursorIcon, DragAndDrop, Frame, Layout, PointerButton, Rect, RichText,
    Slider, Stroke, StrokeKind, TextEdit, TextWrapMode, Ui, Vec2,
};
use egui_extras::{Column, TableBuilder};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub enum DragTrackRef {
    LibraryTrack {
        track: TrackRecord,
    },
    HdFile {
        path: PathBuf,
        display_title: String,
        db_track: Option<TrackRecord>,
    },
}

impl DragTrackRef {
    pub fn display_title(&self) -> &str {
        match self {
            Self::LibraryTrack { track } => &track.title,
            Self::HdFile {
                display_title,
                db_track,
                ..
            } => db_track
                .as_ref()
                .filter(|t| !t.title.is_empty())
                .map(|t| t.title.as_str())
                .unwrap_or(display_title.as_str()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct DraggedTracksPayload {
    pub items: Vec<DragTrackRef>,
    pub source_playlist_id: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub enum DragHoverTarget {
    #[default]
    None,
    Playlist {
        name: String,
        already_source: bool,
    },
    Deck {
        deck: DeckId,
        is_playing: bool,
    },
    SamplePad {
        pad_idx: usize,
        label: String,
    },
}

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
    pub bpm_filter_enabled: bool,
    pub scan_status: Option<String>,
    pub selected_library_ids: BTreeSet<i64>,
    pub last_selected_library_idx: Option<usize>,
    pub selected_hd_paths: BTreeSet<PathBuf>,
    pub last_selected_hd_idx: Option<usize>,
    pub selected_playlist_item_ids: BTreeSet<i64>,
    pub last_selected_playlist_idx: Option<usize>,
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
            selected_library_ids: BTreeSet::new(),
            last_selected_library_idx: None,
            selected_hd_paths: BTreeSet::new(),
            last_selected_hd_idx: None,
            selected_playlist_item_ids: BTreeSet::new(),
            last_selected_playlist_idx: None,
        }
    }
}

pub enum BrowserAction {
    AddMusicFolder,
    RescanFolders,
    AnalyzePendingBpms,
    ResetSessionPlayed,
    PruneMissingTracks,
    ClearLibraryCache,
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
    #[allow(dead_code)]
    AddToPlaylist { playlist_id: i64, track_id: i64 },
    DropTracksToPlaylist { playlist_id: i64, items: Vec<DragTrackRef> },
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
    #[allow(dead_code)]
    HdAddFileToPlaylist { playlist_id: i64, path: PathBuf },
    PrefetchTrack { path: PathBuf, cached_peaks: Option<Vec<u8>> },
}

fn center_cell(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    ui.with_layout(
        Layout::centered_and_justified(egui::Direction::LeftToRight)
            .with_main_justify(false)
            .with_cross_justify(false),
        add_contents,
    );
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
    allow_drop: bool,
    drag_hover_target: &mut DragHoverTarget,
    playlist_drop_rects: &mut Vec<(i64, Rect)>,
) -> Vec<BrowserAction> {
    let mut actions = Vec::new();
    let is_dragging_tracks =
        allow_drop && DragAndDrop::has_payload_of_type::<DraggedTracksPayload>(ui.ctx());
    let os_files_hovered = allow_drop && ui.ctx().input(|i| !i.raw.hovered_files.is_empty());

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
            let avail_w = ui.available_width().max(420.0);
            let avail_h = ui.available_height().max(220.0);
            let sidebar_w = if avail_w < 920.0 {
                (205.0 * font_scale.max(1.0)).min(235.0)
            } else {
                (238.0 * font_scale.max(1.0)).min(285.0)
            };
            let right_w = (avail_w - sidebar_w - 8.0).max(200.0);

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
                                                "{} faixas indexadas • {}✔ tocadas\nBotão direito: Reescanear, BPM, Nova Sessão ou Limpar Cache",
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
                                            ui.separator();
                                            if ui
                                                .button("↻ Limpar faixas movidas / ausentes")
                                                .on_hover_text(
                                                    "Remove apenas músicas cujos arquivos foram movidos ou apagados",
                                                )
                                                .clicked()
                                            {
                                                actions.push(BrowserAction::PruneMissingTracks);
                                                ui.close();
                                            }
                                            if ui
                                                .button(
                                                    RichText::new(
                                                        "✖ Limpar cache (zerar biblioteca)",
                                                    )
                                                    .color(WARN_RED),
                                                )
                                                .on_hover_text(
                                                    "Zera o índice de busca, cache RAM e pastas salvas (ideal ao mudar o local das músicas)",
                                                )
                                                .clicked()
                                            {
                                                actions.push(BrowserAction::ClearLibraryCache);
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
                                                if is_dragging_tracks || os_files_hovered {
                                                    ui.label(
                                                        RichText::new("PLAYLISTS (solte aqui)")
                                                            .size(scaled(11.5, font_scale))
                                                            .strong()
                                                            .color(KEY_LOCK_GREEN),
                                                    );
                                                } else {
                                                    ui.label(
                                                        RichText::new("PLAYLISTS")
                                                            .size(scaled(12.0, font_scale))
                                                            .strong()
                                                            .color(TEXT_MUTED),
                                                    );
                                                }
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

                                            let pointer_pos = if is_dragging_tracks
                                                || os_files_hovered
                                            {
                                                ui.ctx().input(|i| i.pointer.latest_pos())
                                            } else {
                                                None
                                            };
                                            let active_drag_payload = if is_dragging_tracks {
                                                DragAndDrop::payload::<DraggedTracksPayload>(
                                                    ui.ctx(),
                                                )
                                            } else {
                                                None
                                            };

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
                                                let btn_resp = ui.add(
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
                                                );
                                                let clip = ui.clip_rect();
                                                if clip.intersects(btn_resp.rect) {
                                                    playlist_drop_rects
                                                        .push((pl.id, btn_resp.rect.intersect(clip)));
                                                }
                                                if is_dragging_tracks || os_files_hovered {
                                                    let over_btn = pointer_pos.is_some_and(|p| {
                                                        clip.contains(p)
                                                            && btn_resp.rect.contains(p)
                                                    });
                                                    if is_dragging_tracks {
                                                        let already_source = active_drag_payload
                                                            .as_ref()
                                                            .is_some_and(|p| {
                                                                p.source_playlist_id == Some(pl.id)
                                                            });
                                                        if over_btn {
                                                            *drag_hover_target =
                                                                DragHoverTarget::Playlist {
                                                                    name: pl.name.clone(),
                                                                    already_source,
                                                                };
                                                            if !already_source {
                                                                ui.painter().rect_filled(
                                                                    btn_resp.rect,
                                                                    7.0,
                                                                    Color32::from_rgba_unmultiplied(
                                                                        KEY_LOCK_GREEN.r(),
                                                                        KEY_LOCK_GREEN.g(),
                                                                        KEY_LOCK_GREEN.b(),
                                                                        50,
                                                                    ),
                                                                );
                                                                ui.painter().rect_stroke(
                                                                    btn_resp.rect,
                                                                    7.0,
                                                                    Stroke::new(
                                                                        2.0_f32,
                                                                        KEY_LOCK_GREEN,
                                                                    ),
                                                                    StrokeKind::Inside,
                                                                );
                                                            } else {
                                                                ui.painter().rect_stroke(
                                                                    btn_resp.rect,
                                                                    7.0,
                                                                    Stroke::new(1.5_f32, TEXT_MUTED),
                                                                    StrokeKind::Inside,
                                                                );
                                                            }
                                                            if ui.ctx().input(|i| {
                                                                i.pointer.primary_released()
                                                            }) && let Some(dropped) =
                                                                DragAndDrop::take_payload::<
                                                                    DraggedTracksPayload,
                                                                >(
                                                                    ui.ctx()
                                                                )
                                                                && dropped.source_playlist_id
                                                                    != Some(pl.id)
                                                            {
                                                                actions.push(
                                                                    BrowserAction::DropTracksToPlaylist {
                                                                        playlist_id: pl.id,
                                                                        items: dropped.items.clone(),
                                                                    },
                                                                );
                                                            }
                                                        } else if !already_source {
                                                            ui.painter().rect_stroke(
                                                                btn_resp.rect,
                                                                7.0,
                                                                Stroke::new(
                                                                    1.0_f32,
                                                                    Color32::from_rgba_unmultiplied(
                                                                        KEY_LOCK_GREEN.r(),
                                                                        KEY_LOCK_GREEN.g(),
                                                                        KEY_LOCK_GREEN.b(),
                                                                        90,
                                                                    ),
                                                                ),
                                                                StrokeKind::Inside,
                                                            );
                                                        }
                                                    } else if os_files_hovered && over_btn {
                                                        *drag_hover_target =
                                                            DragHoverTarget::Playlist {
                                                                name: pl.name.clone(),
                                                                already_source: false,
                                                            };
                                                        ui.painter().rect_filled(
                                                            btn_resp.rect,
                                                            7.0,
                                                            Color32::from_rgba_unmultiplied(
                                                                KEY_LOCK_GREEN.r(),
                                                                KEY_LOCK_GREEN.g(),
                                                                KEY_LOCK_GREEN.b(),
                                                                50,
                                                            ),
                                                        );
                                                        ui.painter().rect_stroke(
                                                            btn_resp.rect,
                                                            7.0,
                                                            Stroke::new(2.0_f32, KEY_LOCK_GREEN),
                                                            StrokeKind::Inside,
                                                        );
                                                    }
                                                }
                                                if btn_resp.clicked() {
                                                    if ui_state.selection
                                                        != BrowserSelection::Playlist(pl.id)
                                                    {
                                                        ui_state
                                                            .selected_playlist_item_ids
                                                            .clear();
                                                        ui_state.last_selected_playlist_idx = None;
                                                    }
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
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 4.0;
                                                    ui.spacing_mut().button_padding = Vec2::new(6.0, 3.0);
                                                    if ui
                                                        .button(
                                                            RichText::new("Renomear")
                                                                .size(scaled(11.5, font_scale)),
                                                        )
                                                        .clicked()
                                                    {
                                                        ui_state.renaming_playlist =
                                                            Some((pl.id, pl.name.clone()));
                                                    }
                                                    if ui
                                                        .button(
                                                            RichText::new("Exportar")
                                                                .size(scaled(11.5, font_scale)),
                                                        )
                                                        .clicked()
                                                    {
                                                        actions
                                                            .push(BrowserAction::ExportM3u8(pl.id));
                                                    }
                                                    if ui
                                                        .button(
                                                            RichText::new("Excluir")
                                                                .size(scaled(11.5, font_scale))
                                                                .color(crate::ui::theme::DECK_B_TEXT),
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
                                ui_state,
                                pid,
                                pl_name,
                                playlists,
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

fn hd_file_drag_ref(file: &HdAudioFileEntry) -> DragTrackRef {
    let display_title = file
        .db_track
        .as_ref()
        .filter(|t| !t.title.is_empty())
        .map(|t| t.title.clone())
        .unwrap_or_else(|| file.stem.clone());
    DragTrackRef::HdFile {
        path: file.path.clone(),
        display_title,
        db_track: file.db_track.clone(),
    }
}

fn build_hd_drag_items(
    files: &[&HdAudioFileEntry],
    selected: &BTreeSet<PathBuf>,
    fallback_idx: usize,
) -> Vec<DragTrackRef> {
    if selected.len() > 1 && selected.contains(&files[fallback_idx].path) {
        files
            .iter()
            .filter(|f| selected.contains(&f.path))
            .map(|f| hd_file_drag_ref(f))
            .collect()
    } else {
        vec![hd_file_drag_ref(files[fallback_idx])]
    }
}

fn build_library_drag_items(
    tracks: &[TrackRecord],
    selected: &BTreeSet<i64>,
    fallback_idx: usize,
) -> Vec<DragTrackRef> {
    if selected.len() > 1 && selected.contains(&tracks[fallback_idx].id) {
        tracks
            .iter()
            .filter(|t| selected.contains(&t.id))
            .map(|t| DragTrackRef::LibraryTrack { track: t.clone() })
            .collect()
    } else {
        vec![DragTrackRef::LibraryTrack {
            track: tracks[fallback_idx].clone(),
        }]
    }
}

fn build_playlist_drag_items(
    entries: &[PlaylistEntry],
    selected: &BTreeSet<i64>,
    fallback_idx: usize,
) -> Vec<DragTrackRef> {
    if selected.len() > 1 && selected.contains(&entries[fallback_idx].item_id) {
        entries
            .iter()
            .filter(|e| selected.contains(&e.item_id))
            .map(|e| DragTrackRef::LibraryTrack {
                track: e.track.clone(),
            })
            .collect()
    } else {
        vec![DragTrackRef::LibraryTrack {
            track: entries[fallback_idx].track.clone(),
        }]
    }
}

#[allow(clippy::too_many_arguments)]
fn show_track_context_menu(
    ui: &mut Ui,
    playlists: &[PlaylistRecord],
    exclude_playlist_id: Option<i64>,
    load_auto: BrowserAction,
    load_a: BrowserAction,
    load_b: BrowserAction,
    items_for_pl: impl FnOnce() -> Vec<DragTrackRef>,
    actions: &mut Vec<BrowserAction>,
) {
    if ui.button("▶ Carregar no deck livre").clicked() {
        actions.push(load_auto);
        ui.close();
    }
    if ui.button("Carregar no Deck A").clicked() {
        actions.push(load_a);
        ui.close();
    }
    if ui.button("Carregar no Deck B").clicked() {
        actions.push(load_b);
        ui.close();
    }
    let targets: Vec<&PlaylistRecord> = playlists
        .iter()
        .filter(|p| exclude_playlist_id != Some(p.id))
        .collect();
    if !targets.is_empty() {
        ui.separator();
        let mut items_fn = Some(items_for_pl);
        ui.menu_button("➕ Adicionar atalho à playlist", |ui| {
            for pl in targets {
                if ui.button(format!("♪ {}", pl.name)).clicked() {
                    if let Some(build) = items_fn.take() {
                        actions.push(BrowserAction::DropTracksToPlaylist {
                            playlist_id: pl.id,
                            items: build(),
                        });
                    }
                    ui.close();
                }
            }
        });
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
                    let status_text = if hd.loading_dir {
                        "Carregando pasta...".to_string()
                    } else {
                        format!(
                            "{} pastas • {} músicas",
                            hd.subdirs.len(),
                            hd.audio_files.len()
                        )
                    };
                    ui.label(
                        RichText::new(status_text)
                            .size(scaled(13.0, font_scale))
                            .color(if hd.loading_dir { DECK_A } else { TEXT_MUTED }),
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
    let header_h = scaled(28.0, font_scale);
    let row_h = scaled(30.0, font_scale);

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        TableBuilder::new(ui)
            .id_salt("hd_browser_table_v3")
            .auto_shrink([false, false])
            .striped(true)
            .resizable(true)
            .drag_to_scroll(false)
            .sense(egui::Sense::click_and_drag())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(
                Column::initial(scaled(34.0, font_scale))
                    .at_least(28.0)
                    .clip(true)
                    .resizable(true),
            ) // Tipo / ✔
            .column(
                Column::remainder()
                    .at_least(150.0)
                    .clip(true)
                    .resizable(false),
            ) // Nome / Título
            .column(
                Column::initial(scaled(145.0, font_scale))
                    .at_least(75.0)
                    .clip(true)
                    .resizable(true),
            ) // Artista / Formato
            .column(
                Column::initial(scaled(62.0, font_scale))
                    .at_least(48.0)
                    .clip(true)
                    .resizable(true),
            ) // BPM
            .column(
                Column::initial(scaled(80.0, font_scale))
                    .at_least(56.0)
                    .clip(true)
                    .resizable(true),
            ) // Tempo / Tam.
                .header(header_h, |mut header| {
                    let hdr_sz = scaled(13.0, font_scale);
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(RichText::new("✔").size(hdr_sz).strong().color(TEXT_MUTED));
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(
                                RichText::new("Nome / Título")
                                    .size(hdr_sz)
                                    .strong()
                                    .color(TEXT_MUTED),
                            );
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(
                                RichText::new("Artista / Formato")
                                    .size(hdr_sz)
                                    .strong()
                                    .color(TEXT_MUTED),
                            );
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(RichText::new("BPM").size(hdr_sz).strong().color(TEXT_MUTED));
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(
                                RichText::new("Tempo / Tam.")
                                    .size(hdr_sz)
                                    .strong()
                                    .color(TEXT_MUTED),
                            );
                        });
                    });
                })
                .body(|body| {
                    body.rows(row_h, total_rows, |mut row| {
                        let idx = row.index();
                        let item_sz = scaled(14.0, font_scale);
                        let meta_sz = scaled(13.0, font_scale);
                        let mut action_btn_clicked = false;
                        let mut label_dbl_clicked = false;

                if idx < filtered_dirs.len() {
                    let folder = filtered_dirs[idx];
                    row.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(RichText::new("📁").size(item_sz).color(DECK_A));
                        });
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
                        center_cell(ui, |ui| {
                            ui.label(RichText::new("—").size(meta_sz).color(TEXT_MUTED));
                        });
                    });
                    row.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(RichText::new("—").size(meta_sz).color(TEXT_MUTED));
                        });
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
                    let file_idx = idx - filtered_dirs.len();
                    let file = filtered_files[file_idx];
                    let is_selected = ui_state.selected_hd_paths.contains(&file.path);
                    row.set_selected(is_selected);

                    let mut label_clicked = false;
                    let mut label_drag_started = false;
                    let played = file
                        .db_track
                        .as_ref()
                        .is_some_and(|t| t.played_in_session);
                    let prev_play_count = file
                        .db_track
                        .as_ref()
                        .map(|t| t.play_count)
                        .unwrap_or(0);
                    let title = file
                        .db_track
                        .as_ref()
                        .filter(|t| !t.title.is_empty())
                        .map(|t| t.title.as_str())
                        .unwrap_or(&file.stem);

                    row.col(|ui| {
                        center_cell(ui, |ui| {
                            if played {
                                ui.label(
                                    RichText::new("✔")
                                        .size(item_sz)
                                        .strong()
                                        .color(KEY_LOCK_GREEN),
                                )
                                .on_hover_text("Tocada durante o evento atual");
                            } else if prev_play_count > 0 {
                                ui.label(
                                    RichText::new("●")
                                        .size(item_sz)
                                        .strong()
                                        .color(WARN_AMBER),
                                )
                                .on_hover_text(format!(
                                    "Já tocada em evento anterior ({prev_play_count}×) — ainda não tocada hoje"
                                ));
                            } else if file.is_video {
                                ui.label(RichText::new("▶").size(meta_sz).strong().color(DECK_A))
                                    .on_hover_text(
                                        "Arquivo de vídeo (abre tela limpa sem cabeçalho)",
                                    );
                            } else {
                                ui.label(RichText::new("♪").size(meta_sz).color(TEXT_MUTED));
                            }
                        });
                    });

                    row.col(|ui| {
                        let col = if played { KEY_LOCK_GREEN } else { TEXT_PRIMARY };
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
                                .sense(egui::Sense::click_and_drag()),
                            )
                            .on_hover_text(format!(
                                "{}\nDuplo clique: deck vazio/parado • Arraste para uma Playlist (atalho) ou Deck A / B",
                                display_path_string(&file.path)
                            ));
                        if resp.drag_started_by(PointerButton::Primary) {
                            label_drag_started = true;
                        } else if resp.double_clicked() {
                            label_dbl_clicked = true;
                        } else if resp.clicked() {
                            label_clicked = true;
                        }
                        resp.context_menu(|ui| {
                            show_track_context_menu(
                                ui,
                                playlists,
                                None,
                                BrowserAction::HdLoadFileAuto {
                                    path: file.path.clone(),
                                },
                                BrowserAction::HdLoadFile {
                                    deck: DeckId::A,
                                    path: file.path.clone(),
                                },
                                BrowserAction::HdLoadFile {
                                    deck: DeckId::B,
                                    path: file.path.clone(),
                                },
                                || {
                                    build_hd_drag_items(
                                        &filtered_files,
                                        &ui_state.selected_hd_paths,
                                        file_idx,
                                    )
                                },
                                actions,
                            );
                        });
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
                            .sense(egui::Sense::click_and_drag()),
                        );
                        if resp.drag_started_by(PointerButton::Primary) {
                            label_drag_started = true;
                        } else if resp.double_clicked() {
                            label_dbl_clicked = true;
                        } else if resp.clicked() {
                            label_clicked = true;
                        }
                        resp.context_menu(|ui| {
                            show_track_context_menu(
                                ui,
                                playlists,
                                None,
                                BrowserAction::HdLoadFileAuto {
                                    path: file.path.clone(),
                                },
                                BrowserAction::HdLoadFile {
                                    deck: DeckId::A,
                                    path: file.path.clone(),
                                },
                                BrowserAction::HdLoadFile {
                                    deck: DeckId::B,
                                    path: file.path.clone(),
                                },
                                || {
                                    build_hd_drag_items(
                                        &filtered_files,
                                        &ui_state.selected_hd_paths,
                                        file_idx,
                                    )
                                },
                                actions,
                            );
                        });
                    });

                    row.col(|ui| {
                        let bpm_txt = file
                            .db_track
                            .as_ref()
                            .and_then(|t| t.bpm)
                            .map(|b| format!("{b:.1}"))
                            .unwrap_or_else(|| "—".to_string());
                        center_cell(ui, |ui| {
                            ui.label(
                                RichText::new(bpm_txt)
                                    .monospace()
                                    .size(meta_sz)
                                    .color(TEXT_PRIMARY),
                            );
                        });
                    });

                    row.col(|ui| {
                        let dur_or_sz = file
                            .db_track
                            .as_ref()
                            .filter(|t| t.duration_secs > 0.0)
                            .map(|t| format_time(t.duration_secs))
                            .unwrap_or_else(|| format_file_size(file.size_bytes));
                        center_cell(ui, |ui| {
                            ui.label(
                                RichText::new(dur_or_sz)
                                    .monospace()
                                    .size(meta_sz)
                                    .color(TEXT_MUTED),
                            );
                        });
                    });

                    let row_resp = row.response();
                    let drag_started = !action_btn_clicked
                        && (label_drag_started || row_resp.drag_started_by(PointerButton::Primary));
                    if drag_started {
                        if !is_selected {
                            ui_state.selected_hd_paths.clear();
                            ui_state.selected_hd_paths.insert(file.path.clone());
                            ui_state.last_selected_hd_idx = Some(file_idx);
                        }
                        let items = build_hd_drag_items(
                            &filtered_files,
                            &ui_state.selected_hd_paths,
                            file_idx,
                        );
                        DragAndDrop::set_payload(
                            &row_resp.ctx,
                            DraggedTracksPayload {
                                items,
                                source_playlist_id: None,
                            },
                        );
                        row_resp.ctx.set_cursor_icon(CursorIcon::Grabbing);
                    } else if !action_btn_clicked && (label_dbl_clicked || row_resp.double_clicked())
                    {
                        actions.push(BrowserAction::HdLoadFileAuto {
                            path: file.path.clone(),
                        });
                    } else if !action_btn_clicked && (label_clicked || row_resp.clicked()) {
                        let mods = row_resp.ctx.input(|i| i.modifiers);
                        if mods.shift
                            && let Some(anchor) = ui_state.last_selected_hd_idx
                            && anchor < filtered_files.len()
                        {
                            let (lo, hi) = if anchor <= file_idx {
                                (anchor, file_idx)
                            } else {
                                (file_idx, anchor)
                            };
                            if !mods.command {
                                ui_state.selected_hd_paths.clear();
                            }
                            for f in &filtered_files[lo..=hi] {
                                ui_state.selected_hd_paths.insert(f.path.clone());
                            }
                        } else if mods.command {
                            if !ui_state.selected_hd_paths.insert(file.path.clone()) {
                                ui_state.selected_hd_paths.remove(&file.path);
                            }
                            ui_state.last_selected_hd_idx = Some(file_idx);
                        } else {
                            ui_state.selected_hd_paths.clear();
                            ui_state.selected_hd_paths.insert(file.path.clone());
                            ui_state.last_selected_hd_idx = Some(file_idx);
                        }
                        if !file.is_video {
                            let cached_peaks = file
                                .db_track
                                .as_ref()
                                .filter(|t| !t.waveform_peaks.is_empty())
                                .map(|t| t.waveform_peaks.clone());
                            actions.push(BrowserAction::PrefetchTrack {
                                path: file.path.clone(),
                                cached_peaks,
                            });
                        }
                    }
                    row_resp.context_menu(|ui| {
                        show_track_context_menu(
                            ui,
                            playlists,
                            None,
                            BrowserAction::HdLoadFileAuto {
                                path: file.path.clone(),
                            },
                            BrowserAction::HdLoadFile {
                                deck: DeckId::A,
                                path: file.path.clone(),
                            },
                            BrowserAction::HdLoadFile {
                                deck: DeckId::B,
                                path: file.path.clone(),
                            },
                            || {
                                build_hd_drag_items(
                                    &filtered_files,
                                    &ui_state.selected_hd_paths,
                                    file_idx,
                                )
                            },
                            actions,
                        );
                    });
                }
            });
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
    reference_bpm: Option<f64>,
    font_scale: f32,
    actions: &mut Vec<BrowserAction>,
) {
    // Search & Filters toolbar
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("🔍 Buscar:")
                .size(scaled(13.5, font_scale))
                .strong()
                .color(TEXT_MUTED),
        );
        let search_resp = ui.add(
            TextEdit::singleline(&mut filter.query)
                .hint_text("Título, artista, pasta... (Ctrl+F)")
                .desired_width(250.0),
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
            (PlayedFilter::Played, "Já tocadas ✔"),
        ] {
            let selected = filter.played_filter == pf;
            if ui
                .selectable_label(
                    selected,
                    RichText::new(label).size(scaled(13.0, font_scale)),
                )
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
                Button::new(RichText::new(bpm_label).size(scaled(13.0, font_scale))).fill(
                    if ui_state.bpm_filter_enabled {
                        Color32::from_rgba_unmultiplied(0, 210, 255, 55)
                    } else {
                        BG_ELEVATED
                    },
                ),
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
            ui.label(
                RichText::new(format!("{} faixas", tracks.len()))
                    .size(scaled(13.0, font_scale))
                    .color(TEXT_MUTED),
            );
        });
    });

    ui.add_space(4.0);

    let header_h = scaled(28.0, font_scale);
    let row_h = scaled(30.0, font_scale);

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        TableBuilder::new(ui)
            .id_salt("library_tracks_table_v3")
            .auto_shrink([false, false])
            .striped(true)
            .resizable(true)
            .drag_to_scroll(false)
            .sense(egui::Sense::click_and_drag())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(
                Column::initial(scaled(34.0, font_scale))
                    .at_least(28.0)
                    .clip(true)
                    .resizable(true),
            ) // Played ✔
            .column(
                Column::remainder()
                    .at_least(150.0)
                    .clip(true)
                    .resizable(false),
            ) // Title
            .column(
                Column::initial(scaled(145.0, font_scale))
                    .at_least(75.0)
                    .clip(true)
                    .resizable(true),
            ) // Artist
            .column(
                Column::initial(scaled(62.0, font_scale))
                    .at_least(48.0)
                    .clip(true)
                    .resizable(true),
            ) // BPM
            .column(
                Column::initial(scaled(68.0, font_scale))
                    .at_least(52.0)
                    .clip(true)
                    .resizable(true),
            ) // Duration
            .column(
                Column::initial(scaled(46.0, font_scale))
                    .at_least(38.0)
                    .clip(true)
                    .resizable(true),
            ) // Play count
                .header(header_h, |mut header| {
                    let hdr_sz = scaled(13.0, font_scale);
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(RichText::new("✔").size(hdr_sz).strong().color(TEXT_MUTED));
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            if sort_header_btn(ui, "Título", SortColumn::Title, filter, font_scale)
                            {
                                actions.push(BrowserAction::SearchChanged);
                            }
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            if sort_header_btn(
                                ui,
                                "Artista",
                                SortColumn::Artist,
                                filter,
                                font_scale,
                            ) {
                                actions.push(BrowserAction::SearchChanged);
                            }
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            if sort_header_btn(ui, "BPM", SortColumn::Bpm, filter, font_scale) {
                                actions.push(BrowserAction::SearchChanged);
                            }
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            if sort_header_btn(
                                ui,
                                "Duração",
                                SortColumn::Duration,
                                filter,
                                font_scale,
                            ) {
                                actions.push(BrowserAction::SearchChanged);
                            }
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            if sort_header_btn(
                                ui,
                                "Toc.",
                                SortColumn::PlayCount,
                                filter,
                                font_scale,
                            ) {
                                actions.push(BrowserAction::SearchChanged);
                            }
                        });
                    });
                })
                .body(|body| {
                    body.rows(row_h, tracks.len(), |mut row| {
                        let idx = row.index();
                        let track = &tracks[idx];
                        let is_selected = ui_state.selected_library_ids.contains(&track.id);
                        row.set_selected(is_selected);

                        let is_video = is_supported_video_ext(Path::new(&track.path));
                        let text_col = if track.played_in_session {
                            KEY_LOCK_GREEN
                        } else {
                            TEXT_PRIMARY
                        };
                        let item_sz = scaled(14.5, font_scale);
                        let meta_sz = scaled(13.5, font_scale);
                        let mut label_dbl_clicked = false;
                        let mut label_clicked = false;
                        let mut label_drag_started = false;

                row.col(|ui| {
                    let (badge, col, tip) = if track.played_in_session {
                        ("✔", KEY_LOCK_GREEN, "Tocada durante o evento atual".to_string())
                    } else if track.play_count > 0 {
                        (
                            "●",
                            WARN_AMBER,
                            format!(
                                "Já tocada em evento anterior ({}×) — ainda não tocada hoje",
                                track.play_count
                            ),
                        )
                    } else if is_video {
                        ("▶", DECK_A, "Vídeo (abre tela limpa sem cabeçalho)".to_string())
                    } else {
                        ("♪", TEXT_MUTED, "Ainda não tocada".to_string())
                    };
                    center_cell(ui, |ui| {
                        ui.label(RichText::new(badge).size(item_sz).strong().color(col))
                            .on_hover_text(tip);
                    });
                });

                row.col(|ui| {
                    let title_text = if is_video {
                        format!("[VID] {}", track.title)
                    } else {
                        track.title.clone()
                    };
                    let r = ui
                        .add(
                            egui::Label::new(
                                RichText::new(title_text).size(item_sz).color(text_col),
                            )
                            .truncate()
                            .sense(egui::Sense::click_and_drag()),
                        )
                        .on_hover_text(format!(
                            "{}\nDuplo clique: deck vazio/parado • Arraste para uma Playlist (atalho) ou Deck A / B",
                            display_path_string(Path::new(&track.path))
                        ));
                    if r.drag_started_by(PointerButton::Primary) {
                        label_drag_started = true;
                    } else if r.double_clicked() {
                        label_dbl_clicked = true;
                    } else if r.clicked() {
                        label_clicked = true;
                    }
                    r.context_menu(|ui| {
                        show_track_context_menu(
                            ui,
                            playlists,
                            None,
                            BrowserAction::LoadTrackAuto {
                                track: Box::new(track.clone()),
                            },
                            BrowserAction::LoadTrack {
                                deck: DeckId::A,
                                track: Box::new(track.clone()),
                            },
                            BrowserAction::LoadTrack {
                                deck: DeckId::B,
                                track: Box::new(track.clone()),
                            },
                            || {
                                build_library_drag_items(
                                    tracks,
                                    &ui_state.selected_library_ids,
                                    idx,
                                )
                            },
                            actions,
                        );
                    });
                });

                row.col(|ui| {
                    let r = ui.add(
                        egui::Label::new(
                            RichText::new(&track.artist)
                                .size(meta_sz)
                                .color(TEXT_SECONDARY),
                        )
                        .truncate()
                        .sense(egui::Sense::click_and_drag()),
                    );
                    if r.drag_started_by(PointerButton::Primary) {
                        label_drag_started = true;
                    } else if r.double_clicked() {
                        label_dbl_clicked = true;
                    } else if r.clicked() {
                        label_clicked = true;
                    }
                    r.context_menu(|ui| {
                        show_track_context_menu(
                            ui,
                            playlists,
                            None,
                            BrowserAction::LoadTrackAuto {
                                track: Box::new(track.clone()),
                            },
                            BrowserAction::LoadTrack {
                                deck: DeckId::A,
                                track: Box::new(track.clone()),
                            },
                            BrowserAction::LoadTrack {
                                deck: DeckId::B,
                                track: Box::new(track.clone()),
                            },
                            || {
                                build_library_drag_items(
                                    tracks,
                                    &ui_state.selected_library_ids,
                                    idx,
                                )
                            },
                            actions,
                        );
                    });
                });

                row.col(|ui| {
                    let bpm_txt = track
                        .bpm
                        .map(|b| format!("{b:.1}"))
                        .unwrap_or_else(|| "...".to_string());
                    center_cell(ui, |ui| {
                        ui.label(
                            RichText::new(bpm_txt)
                                .monospace()
                                .size(meta_sz)
                                .color(TEXT_PRIMARY),
                        );
                    });
                });

                row.col(|ui| {
                    center_cell(ui, |ui| {
                        ui.label(
                            RichText::new(format_time(track.duration_secs))
                                .monospace()
                                .size(meta_sz)
                                .color(TEXT_MUTED),
                        );
                    });
                });

                row.col(|ui| {
                    center_cell(ui, |ui| {
                        ui.label(
                            RichText::new(format!("{}", track.play_count))
                                .monospace()
                                .size(meta_sz)
                                .color(TEXT_MUTED),
                        );
                    });
                });

                let row_resp = row.response();
                let drag_started =
                    label_drag_started || row_resp.drag_started_by(PointerButton::Primary);
                if drag_started {
                    if !is_selected {
                        ui_state.selected_library_ids.clear();
                        ui_state.selected_library_ids.insert(track.id);
                        ui_state.last_selected_library_idx = Some(idx);
                    }
                    let items =
                        build_library_drag_items(tracks, &ui_state.selected_library_ids, idx);
                    DragAndDrop::set_payload(
                        &row_resp.ctx,
                        DraggedTracksPayload {
                            items,
                            source_playlist_id: None,
                        },
                    );
                    row_resp.ctx.set_cursor_icon(CursorIcon::Grabbing);
                } else if label_dbl_clicked || row_resp.double_clicked() {
                    actions.push(BrowserAction::LoadTrackAuto {
                        track: Box::new(track.clone()),
                    });
                } else if label_clicked || row_resp.clicked() {
                    let mods = row_resp.ctx.input(|i| i.modifiers);
                    if mods.shift
                        && let Some(anchor) = ui_state.last_selected_library_idx
                        && anchor < tracks.len()
                    {
                        let (lo, hi) = if anchor <= idx {
                            (anchor, idx)
                        } else {
                            (idx, anchor)
                        };
                        if !mods.command {
                            ui_state.selected_library_ids.clear();
                        }
                        for t in &tracks[lo..=hi] {
                            ui_state.selected_library_ids.insert(t.id);
                        }
                    } else if mods.command {
                        if !ui_state.selected_library_ids.insert(track.id) {
                            ui_state.selected_library_ids.remove(&track.id);
                        }
                        ui_state.last_selected_library_idx = Some(idx);
                    } else {
                        ui_state.selected_library_ids.clear();
                        ui_state.selected_library_ids.insert(track.id);
                        ui_state.last_selected_library_idx = Some(idx);
                    }
                    if !is_video {
                        let cached_peaks = if track.waveform_peaks.is_empty() {
                            None
                        } else {
                            Some(track.waveform_peaks.clone())
                        };
                        actions.push(BrowserAction::PrefetchTrack {
                            path: PathBuf::from(&track.path),
                            cached_peaks,
                        });
                    }
                }
                row_resp.context_menu(|ui| {
                    show_track_context_menu(
                        ui,
                        playlists,
                        None,
                        BrowserAction::LoadTrackAuto {
                            track: Box::new(track.clone()),
                        },
                        BrowserAction::LoadTrack {
                            deck: DeckId::A,
                            track: Box::new(track.clone()),
                        },
                        BrowserAction::LoadTrack {
                            deck: DeckId::B,
                            track: Box::new(track.clone()),
                        },
                        || {
                            build_library_drag_items(
                                tracks,
                                &ui_state.selected_library_ids,
                                idx,
                            )
                        },
                        actions,
                    );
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
    ui_state: &mut BrowserUiState,
    playlist_id: i64,
    playlist_name: &str,
    playlists: &[PlaylistRecord],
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
                let auto_fg = if entries.is_empty() {
                    TEXT_MUTED
                } else if is_this_automix {
                    DARK_TEXT_ON_ACCENT
                } else {
                    Color32::WHITE
                };
                if ui
                    .add_enabled(
                        !entries.is_empty(),
                        Button::new(
                            RichText::new(auto_label)
                                .size(scaled(13.0, font_scale))
                                .strong()
                                .color(auto_fg),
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
                let xf_resp = ui
                    .add(
                        Slider::new(&mut cfg.crossfade_secs, 2.0..=16.0)
                            .step_by(1.0)
                            .suffix("s"),
                    )
                    .on_hover_text("Duplo clique para voltar a 6s");
                if slider_reset_on_double_click(ui, &xf_resp, &mut cfg.crossfade_secs, 6.0) {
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

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        TableBuilder::new(ui)
            .id_salt("playlist_items_table_v3")
            .auto_shrink([false, false])
            .striped(true)
            .resizable(true)
            .drag_to_scroll(false)
            .sense(egui::Sense::click_and_drag())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(
                Column::initial(scaled(32.0, font_scale))
                    .at_least(26.0)
                    .clip(true)
                    .resizable(true),
            ) // #
            .column(
                Column::initial(scaled(34.0, font_scale))
                    .at_least(28.0)
                    .clip(true)
                    .resizable(true),
            ) // ✔
            .column(
                Column::remainder()
                    .at_least(140.0)
                    .clip(true)
                    .resizable(false),
            ) // Title
            .column(
                Column::initial(scaled(130.0, font_scale))
                    .at_least(70.0)
                    .clip(true)
                    .resizable(true),
            ) // Artist
            .column(
                Column::initial(scaled(62.0, font_scale))
                    .at_least(48.0)
                    .clip(true)
                    .resizable(true),
            ) // BPM
            .column(
                Column::initial(scaled(66.0, font_scale))
                    .at_least(52.0)
                    .clip(true)
                    .resizable(true),
            ) // Duration
            .column(
                Column::initial(scaled(112.0, font_scale))
                    .at_least(96.0)
                    .clip(true)
                    .resizable(true),
            ) // Ordem
                .header(header_h, |mut header| {
                    let hdr_sz = scaled(13.0, font_scale);
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(RichText::new("#").size(hdr_sz).strong().color(TEXT_MUTED));
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(RichText::new("✔").size(hdr_sz).strong().color(TEXT_MUTED));
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(
                                RichText::new("Título")
                                    .size(hdr_sz)
                                    .strong()
                                    .color(TEXT_MUTED),
                            );
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(
                                RichText::new("Artista")
                                    .size(hdr_sz)
                                    .strong()
                                    .color(TEXT_MUTED),
                            );
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(RichText::new("BPM").size(hdr_sz).strong().color(TEXT_MUTED));
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(
                                RichText::new("Duração")
                                    .size(hdr_sz)
                                    .strong()
                                    .color(TEXT_MUTED),
                            );
                        });
                    });
                    header.col(|ui| {
                        center_cell(ui, |ui| {
                            ui.label(
                                RichText::new("Ordem")
                                    .size(hdr_sz)
                                    .strong()
                                    .color(TEXT_MUTED),
                            );
                        });
                    });
                })
        .body(|body| {
            body.rows(row_h, len, |mut row| {
                let idx = row.index();
                let entry = &entries[idx];
                let track = &entry.track;
                let is_selected = ui_state.selected_playlist_item_ids.contains(&entry.item_id);
                row.set_selected(is_selected);

                let is_video = is_supported_video_ext(Path::new(&track.path));
                let is_current = is_this_automix && automix.current_queue_index == Some(idx);

                let row_col = if is_current {
                    AUTOMIX_PURPLE
                } else if track.played_in_session {
                    KEY_LOCK_GREEN
                } else {
                    TEXT_PRIMARY
                };
                let item_sz = scaled(14.5, font_scale);
                let meta_sz = scaled(13.5, font_scale);
                let btn_h = scaled(24.0, font_scale);
                let mut action_btn_clicked = false;
                let mut label_dbl_clicked = false;
                let mut label_clicked = false;
                let mut label_drag_started = false;

                row.col(|ui| {
                    center_cell(ui, |ui| {
                        ui.label(
                            RichText::new(format!("{}", idx + 1))
                                .size(meta_sz)
                                .color(TEXT_MUTED),
                        );
                    });
                });

                row.col(|ui| {
                    let (badge, col, tip) = if track.played_in_session {
                        ("✔", KEY_LOCK_GREEN, "Tocada durante o evento atual".to_string())
                    } else if track.play_count > 0 {
                        (
                            "●",
                            WARN_AMBER,
                            format!(
                                "Já tocada em evento anterior ({}×) — ainda não tocada hoje",
                                track.play_count
                            ),
                        )
                    } else if is_video {
                        ("▶", DECK_A, "Vídeo (abre tela limpa sem cabeçalho)".to_string())
                    } else {
                        ("♪", TEXT_MUTED, "Ainda não tocada".to_string())
                    };
                    center_cell(ui, |ui| {
                        ui.label(RichText::new(badge).size(item_sz).strong().color(col))
                            .on_hover_text(tip);
                    });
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
                            .sense(egui::Sense::click_and_drag()),
                        )
                        .on_hover_text(
                            "Duplo clique: deck vazio/parado • Arraste para outra Playlist (atalho) ou Deck A / B",
                        );
                    if r.drag_started_by(PointerButton::Primary) {
                        label_drag_started = true;
                    } else if r.double_clicked() {
                        label_dbl_clicked = true;
                    } else if r.clicked() {
                        label_clicked = true;
                    }
                    r.context_menu(|ui| {
                        show_track_context_menu(
                            ui,
                            playlists,
                            Some(playlist_id),
                            BrowserAction::LoadTrackAuto {
                                track: Box::new(track.clone()),
                            },
                            BrowserAction::LoadTrack {
                                deck: DeckId::A,
                                track: Box::new(track.clone()),
                            },
                            BrowserAction::LoadTrack {
                                deck: DeckId::B,
                                track: Box::new(track.clone()),
                            },
                            || {
                                build_playlist_drag_items(
                                    entries,
                                    &ui_state.selected_playlist_item_ids,
                                    idx,
                                )
                            },
                            actions,
                        );
                    });
                });

                row.col(|ui| {
                    let r = ui.add(
                        egui::Label::new(
                            RichText::new(&track.artist)
                                .size(meta_sz)
                                .color(TEXT_SECONDARY),
                        )
                        .truncate()
                        .sense(egui::Sense::click_and_drag()),
                    );
                    if r.drag_started_by(PointerButton::Primary) {
                        label_drag_started = true;
                    } else if r.double_clicked() {
                        label_dbl_clicked = true;
                    } else if r.clicked() {
                        label_clicked = true;
                    }
                    r.context_menu(|ui| {
                        show_track_context_menu(
                            ui,
                            playlists,
                            Some(playlist_id),
                            BrowserAction::LoadTrackAuto {
                                track: Box::new(track.clone()),
                            },
                            BrowserAction::LoadTrack {
                                deck: DeckId::A,
                                track: Box::new(track.clone()),
                            },
                            BrowserAction::LoadTrack {
                                deck: DeckId::B,
                                track: Box::new(track.clone()),
                            },
                            || {
                                build_playlist_drag_items(
                                    entries,
                                    &ui_state.selected_playlist_item_ids,
                                    idx,
                                )
                            },
                            actions,
                        );
                    });
                });

                row.col(|ui| {
                    let bpm_txt = track
                        .bpm
                        .map(|b| format!("{b:.1}"))
                        .unwrap_or_else(|| "...".to_string());
                    center_cell(ui, |ui| {
                        ui.label(
                            RichText::new(bpm_txt)
                                .monospace()
                                .size(meta_sz)
                                .color(TEXT_PRIMARY),
                        );
                    });
                });

                row.col(|ui| {
                    center_cell(ui, |ui| {
                        ui.label(
                            RichText::new(format_time(track.duration_secs))
                                .monospace()
                                .size(meta_sz)
                                .color(TEXT_MUTED),
                        );
                    });
                });

                row.col(|ui| {
                    let cell_rect = ui.max_rect();
                    if ui.input(|i| {
                        (i.pointer.primary_clicked()
                            || i.pointer.button_double_clicked(PointerButton::Primary))
                            && i.pointer
                                .interact_pos()
                                .is_some_and(|p| cell_rect.contains(p))
                    }) {
                        action_btn_clicked = true;
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        ui.spacing_mut().button_padding = Vec2::new(4.0, 2.0);
                        if ui
                            .add_enabled(
                                idx > 0,
                                Button::new(RichText::new("⬆").size(meta_sz))
                                    .min_size(Vec2::new(scaled(24.0, font_scale), btn_h)),
                            )
                            .on_hover_text("Subir na playlist")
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
                                    .min_size(Vec2::new(scaled(24.0, font_scale), btn_h)),
                            )
                            .on_hover_text("Descer na playlist")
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
                                    RichText::new("✖")
                                        .size(meta_sz)
                                        .color(crate::ui::theme::DECK_B_TEXT),
                                )
                                .min_size(Vec2::new(scaled(24.0, font_scale), btn_h)),
                            )
                            .on_hover_text("Remover da playlist")
                            .clicked()
                        {
                            action_btn_clicked = true;
                            actions.push(BrowserAction::RemovePlaylistItem(entry.item_id));
                        }
                    });
                });

                let row_resp = row.response();
                let drag_started = !action_btn_clicked
                    && (label_drag_started || row_resp.drag_started_by(PointerButton::Primary));
                if drag_started {
                    if !is_selected {
                        ui_state.selected_playlist_item_ids.clear();
                        ui_state.selected_playlist_item_ids.insert(entry.item_id);
                        ui_state.last_selected_playlist_idx = Some(idx);
                    }
                    let items = build_playlist_drag_items(
                        entries,
                        &ui_state.selected_playlist_item_ids,
                        idx,
                    );
                    DragAndDrop::set_payload(
                        &row_resp.ctx,
                        DraggedTracksPayload {
                            items,
                            source_playlist_id: Some(playlist_id),
                        },
                    );
                    row_resp.ctx.set_cursor_icon(CursorIcon::Grabbing);
                } else if !action_btn_clicked && (label_dbl_clicked || row_resp.double_clicked()) {
                    actions.push(BrowserAction::LoadTrackAuto {
                        track: Box::new(track.clone()),
                    });
                } else if !action_btn_clicked && (label_clicked || row_resp.clicked()) {
                    let mods = row_resp.ctx.input(|i| i.modifiers);
                    if mods.shift
                        && let Some(anchor) = ui_state.last_selected_playlist_idx
                        && anchor < entries.len()
                    {
                        let (lo, hi) = if anchor <= idx {
                            (anchor, idx)
                        } else {
                            (idx, anchor)
                        };
                        if !mods.command {
                            ui_state.selected_playlist_item_ids.clear();
                        }
                        for e in &entries[lo..=hi] {
                            ui_state.selected_playlist_item_ids.insert(e.item_id);
                        }
                    } else if mods.command {
                        if !ui_state.selected_playlist_item_ids.insert(entry.item_id) {
                            ui_state.selected_playlist_item_ids.remove(&entry.item_id);
                        }
                        ui_state.last_selected_playlist_idx = Some(idx);
                    } else {
                        ui_state.selected_playlist_item_ids.clear();
                        ui_state.selected_playlist_item_ids.insert(entry.item_id);
                        ui_state.last_selected_playlist_idx = Some(idx);
                    }
                    if !is_video {
                        let cached_peaks = if track.waveform_peaks.is_empty() {
                            None
                        } else {
                            Some(track.waveform_peaks.clone())
                        };
                        actions.push(BrowserAction::PrefetchTrack {
                            path: PathBuf::from(&track.path),
                            cached_peaks,
                        });
                    }
                }
                row_resp.context_menu(|ui| {
                    show_track_context_menu(
                        ui,
                        playlists,
                        Some(playlist_id),
                        BrowserAction::LoadTrackAuto {
                            track: Box::new(track.clone()),
                        },
                        BrowserAction::LoadTrack {
                            deck: DeckId::A,
                            track: Box::new(track.clone()),
                        },
                        BrowserAction::LoadTrack {
                            deck: DeckId::B,
                            track: Box::new(track.clone()),
                        },
                        || {
                            build_playlist_drag_items(
                                entries,
                                &ui_state.selected_playlist_item_ids,
                                idx,
                            )
                        },
                        actions,
                    );
                });
            });
        });
        });
}
