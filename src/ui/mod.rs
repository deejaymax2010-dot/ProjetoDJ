pub mod audio_settings;
pub mod browser_view;
pub mod deck_view;
pub mod minimix_view;
pub mod mixer_view;
pub mod sampler_view;
pub mod theme;

use crate::analysis::{AnalysisResult, AnalysisWorker};
use crate::audio::AudioEngine;
use crate::audio::deck::DeckId;
use crate::audio::decode::{TrackAudio, decode_audio_file_cancellable};
use crate::audio::dsp::{equal_power_crossfade, lufs_gain_multiplier};
use crate::audio::sampler::{PADS_PER_BANK, SampleAudio, TOTAL_SAMPLER_PADS};
use crate::automix::{AutomixAction, AutomixController, DeckSnapshot, compute_sync_ratio};
use crate::config::{AppConfig, ChannelRouting, ShortcutAction, db_path_for};
use crate::library::db::{LibraryDb, PlaylistEntry, PlaylistRecord, SearchFilter, TrackRecord};
use crate::library::fs_browser::HdBrowserState;
use crate::library::{
    FolderWatcher, ScanProgress, canonical_path_string, display_path_string, index_single_file,
    is_supported_media_ext, is_supported_video_ext, scan_folders_bg,
};
use crate::ui::audio_settings::{
    AudioSettingsModal, SettingsTab, shortcut_released, shortcut_triggered,
};
use crate::ui::browser_view::{
    BrowserAction, BrowserSelection, BrowserUiState, DragHoverTarget, DragTrackRef,
    DraggedTracksPayload, draw_browser_panel,
};
use crate::ui::deck_view::{DeckUiAction, DeckUiState, draw_deck_panel};
use crate::ui::minimix_view::{
    MiniMixUiAction, MiniMixUiState, draw_minimix_tab, draw_sideview_effects_panel,
};
use crate::ui::mixer_view::draw_mixer_panel;
use crate::ui::sampler_view::{
    SamplerUiAction, SamplerUiState, draw_pad_editor_modal, draw_sideview_sampler_panel,
};
use crate::ui::theme::{
    AUTOMIX_PURPLE, BG_ELEVATED, BG_INPUT, BG_MAIN, BG_PANEL, BORDER_SUBTLE, DARK_TEXT_ON_ACCENT,
    DECK_A, DECK_B, KEY_LOCK_GREEN, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WARN_AMBER, WARN_RED,
    apply_studio_theme, draw_pill, draw_vu_meter_horizontal, scaled, slider_reset_on_double_click,
};
use crate::video::FloatingVideoPlayer;
use crossbeam_channel::{Receiver, Sender, unbounded};
use egui::{Align, Button, Color32, Frame, Layout, RichText, Sense, Slider, Stroke, Vec2};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MainTab {
    DjDecks,
    MiniMix,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SideviewTab {
    Sample,
    Playlist,
    Effects,
}

struct LoadedSampleMsg {
    pad_idx: usize,
    path: PathBuf,
    auto_rename: bool,
    audio: Result<Arc<SampleAudio>, String>,
}

struct LoadedTrackMsg {
    deck: DeckId,
    generation: u64,
    track: TrackRecord,
    audio: Result<Arc<TrackAudio>, String>,
}

struct PrefetchedAudioMsg {
    prefetch_gen: u64,
    path: String,
    audio: Option<Arc<TrackAudio>>,
}

struct PendingPrefetchLoad {
    deck: DeckId,
    generation: u64,
    track: TrackRecord,
    autoplay: bool,
}

#[derive(Clone)]
struct PendingDeckLoadConfirm {
    deck: DeckId,
    track: TrackRecord,
}

/// Pure decision function for smart double-click loading:
/// 1. Prefers an empty deck (A then B) — never picks a deck flagged as playing
/// 2. Otherwise prefers a deck that is NOT currently playing (alternating if both paused)
/// 3. Never interrupts when both decks are actively playing (`None`)
pub fn choose_deck_for_double_click(
    a_has_track: bool,
    a_playing: bool,
    b_has_track: bool,
    b_playing: bool,
    last_loaded: Option<DeckId>,
) -> Option<DeckId> {
    if !a_has_track && !a_playing {
        return Some(DeckId::A);
    }
    if !b_has_track && !b_playing {
        return Some(DeckId::B);
    }
    match (a_playing, b_playing) {
        (false, true) => Some(DeckId::A),
        (true, false) => Some(DeckId::B),
        (false, false) => match last_loaded {
            Some(DeckId::A) => Some(DeckId::B),
            _ => Some(DeckId::A),
        },
        (true, true) => None,
    }
}

/// Returns `true` when loading a video onto `target_deck` must NOT steal the shared `mpv`
/// window yet because the OTHER deck is actively playing and this load is paused (`!autoplay`).
pub fn should_defer_video_open(
    target_deck: DeckId,
    autoplay: bool,
    a_playing: bool,
    b_playing: bool,
) -> bool {
    if autoplay {
        return false;
    }
    match target_deck {
        DeckId::A => b_playing,
        DeckId::B => a_playing,
    }
}

/// Decides whether the single shared `mpv` visual window should switch to another playing
/// AudioEngine-driven video deck (e.g. when the deck on screen pauses, or the crossfader is
/// slammed fully to one side while both video decks are playing simultaneously).
pub fn choose_active_video_deck_for_dual_play(
    active_deck: Option<DeckId>,
    a_video_audio_playing: bool,
    b_video_audio_playing: bool,
    crossfader: f32,
) -> Option<DeckId> {
    match (active_deck, a_video_audio_playing, b_video_audio_playing) {
        (Some(DeckId::A), false, true) => Some(DeckId::B),
        (Some(DeckId::B), true, false) => Some(DeckId::A),
        (_, true, true) => {
            if crossfader <= -0.85 {
                Some(DeckId::A)
            } else if crossfader >= 0.85 {
                Some(DeckId::B)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Estimates a smooth visual meter level (`0.0..=1.0`) from the track's waveform peaks
/// while a video is temporarily running in `is_video_only` fallback mode (e.g. audio offline
/// or codec unsupported by Symphonia).
pub fn estimate_fallback_video_level(
    peaks: &[u8],
    pos_secs: f64,
    dur_secs: f64,
    gain: f32,
) -> f32 {
    if peaks.is_empty()
        || !pos_secs.is_finite()
        || !dur_secs.is_finite()
        || dur_secs <= 0.0
        || !gain.is_finite()
        || gain <= 0.0
    {
        return 0.0;
    }
    let frac = (pos_secs / dur_secs).clamp(0.0, 1.0);
    let max_idx = peaks.len() - 1;
    let center = ((frac * max_idx as f64).round() as usize).min(max_idx);
    let start = center.saturating_sub(1);
    let end = (center + 1).min(max_idx);
    let mut sum = 0u32;
    let mut count = 0u32;
    for &p in &peaks[start..=end] {
        sum += p as u32;
        count += 1;
    }
    if count == 0 {
        return 0.0;
    }
    let env = (sum as f32 / count as f32) / 255.0;
    (env * gain).clamp(0.0, 1.0)
}

pub struct RustDjApp {
    config: AppConfig,
    db: LibraryDb,
    audio: AudioEngine,
    analyzer: AnalysisWorker,
    folder_watcher: FolderWatcher,
    automix: AutomixController,
    video_player: FloatingVideoPlayer,

    active_main_tab: MainTab,
    sideview_tab: SideviewTab,
    sideview_playlist_id: Option<i64>,
    sideview_playlist_entries: Vec<PlaylistEntry>,
    sampler_ui: SamplerUiState,
    minimix_ui: MiniMixUiState,
    sample_load_tx: Sender<LoadedSampleMsg>,
    sample_load_rx: Receiver<LoadedSampleMsg>,

    deck_a_ui: DeckUiState,
    deck_b_ui: DeckUiState,
    deck_a_is_video: bool,
    deck_b_is_video: bool,
    was_audio_playing_a: bool,
    was_audio_playing_b: bool,
    fallback_peak_a: f32,
    fallback_peak_b: f32,
    fallback_lufs_m: f32,
    fallback_lufs_s: f32,
    pending_autoplay_a: bool,
    pending_autoplay_b: bool,
    load_gen_a: u64,
    load_gen_b: u64,
    load_cancel_a: Option<Arc<AtomicBool>>,
    load_cancel_b: Option<Arc<AtomicBool>>,
    last_loaded_deck: Option<DeckId>,
    audio_ram_cache: Vec<(String, Arc<TrackAudio>)>,
    prefetch_tx: Sender<PrefetchedAudioMsg>,
    prefetch_rx: Receiver<PrefetchedAudioMsg>,
    prefetch_gen: u64,
    prefetch_in_flight: Option<(u64, String, Arc<AtomicBool>)>,
    pending_prefetch_load: Option<PendingPrefetchLoad>,

    browser_ui: BrowserUiState,
    hd_browser: HdBrowserState,
    search_filter: SearchFilter,
    tracks_cache: Vec<TrackRecord>,
    total_counts: (usize, usize),
    playlists_cache: Vec<PlaylistRecord>,
    playlist_entries_cache: Vec<PlaylistEntry>,
    automix_entries_cache: Vec<PlaylistEntry>,

    audio_modal: AudioSettingsModal,
    pending_deck_confirm: Option<PendingDeckLoadConfirm>,
    scan_rx: Option<Receiver<ScanProgress>>,
    load_tx: Sender<LoadedTrackMsg>,
    load_rx: Receiver<LoadedTrackMsg>,

    status_banner: Option<(String, bool, Instant)>,
    last_frame_at: Instant,
    is_fullscreen: bool,
    logo_tex: egui::TextureHandle,
}

impl RustDjApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let config = AppConfig::load();
        apply_studio_theme(&cc.egui_ctx, config.ui_font_scale);
        if config.start_fullscreen {
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        }

        let database_path = db_path_for(&config);
        let db = LibraryDb::open(&database_path).expect("Falha ao abrir banco SQLite da biblioteca");
        // Cada abertura inicia um novo evento: músicas de eventos anteriores ficam com ● amarelo
        // e só ficam ✔ verde ao serem tocadas durante o evento atual.
        let _ = db.reset_session_played();
        let audio = AudioEngine::start(&config.audio, &config.sampler, &config.minimix);
        audio.deck_a.set_tempo(1.0, config.default_key_lock);
        audio.deck_b.set_tempo(1.0, config.default_key_lock);
        let analyzer = AnalysisWorker::start(database_path.clone());
        let folder_watcher = FolderWatcher::start(
            database_path.clone(),
            config.music_folders.clone(),
            analyzer.paused_handle(),
        );

        let initial_hd_dir = config
            .last_hd_folder
            .as_deref()
            .map(Path::new)
            .filter(|p| p.is_dir())
            .or_else(|| {
                config
                    .music_folders
                    .first()
                    .map(|s| Path::new(s.as_str()))
                    .filter(|p| p.is_dir())
            });
        let hd_browser = HdBrowserState::new(initial_hd_dir, database_path);

        let (load_tx, load_rx) = unbounded();
        let (prefetch_tx, prefetch_rx) = unbounded();
        let (sample_load_tx, sample_load_rx) = unbounded();
        let audio_modal = AudioSettingsModal::new(&config.audio);
        let default_pitch = config.default_pitch_range_pct.clamp(8.0, 50.0);
        let start_fs = config.start_fullscreen;
        let deck_a_ui = DeckUiState {
            pitch_range_pct: default_pitch,
            ..DeckUiState::default()
        };
        let deck_b_ui = DeckUiState {
            pitch_range_pct: default_pitch,
            ..DeckUiState::default()
        };

        let logo_img = egui::ColorImage::from_rgba_unmultiplied(
            [64, 64],
            include_bytes!("../../assets/rustdj_icon_64.rgba"),
        );
        let logo_tex = cc.egui_ctx.load_texture(
            "rustdj_logo",
            logo_img,
            egui::TextureOptions::LINEAR,
        );

        let mut app = Self {
            config,
            db,
            audio,
            analyzer,
            folder_watcher,
            automix: AutomixController::new(),
            video_player: FloatingVideoPlayer::new(),
            active_main_tab: MainTab::DjDecks,
            sideview_tab: SideviewTab::Sample,
            sideview_playlist_id: None,
            sideview_playlist_entries: Vec::new(),
            sampler_ui: SamplerUiState::default(),
            minimix_ui: MiniMixUiState::default(),
            sample_load_tx,
            sample_load_rx,
            deck_a_ui,
            deck_b_ui,
            deck_a_is_video: false,
            deck_b_is_video: false,
            was_audio_playing_a: false,
            was_audio_playing_b: false,
            fallback_peak_a: 0.0,
            fallback_peak_b: 0.0,
            fallback_lufs_m: -60.0,
            fallback_lufs_s: -60.0,
            pending_autoplay_a: false,
            pending_autoplay_b: false,
            load_gen_a: 0,
            load_gen_b: 0,
            load_cancel_a: None,
            load_cancel_b: None,
            last_loaded_deck: None,
            audio_ram_cache: Vec::new(),
            prefetch_tx,
            prefetch_rx,
            prefetch_gen: 0,
            prefetch_in_flight: None,
            pending_prefetch_load: None,
            browser_ui: BrowserUiState::default(),
            hd_browser,
            search_filter: SearchFilter::default(),
            tracks_cache: Vec::new(),
            total_counts: (0, 0),
            playlists_cache: Vec::new(),
            playlist_entries_cache: Vec::new(),
            automix_entries_cache: Vec::new(),
            audio_modal,
            pending_deck_confirm: None,
            scan_rx: None,
            load_tx,
            load_rx,
            status_banner: None,
            last_frame_at: Instant::now(),
            is_fullscreen: start_fs,
            logo_tex,
        };

        if app.audio.status.fallback_used {
            let dev = app.audio.status.device_name.clone();
            app.set_banner(
                format!("Placa externa indisponível — usando placa interna: {dev}"),
                false,
            );
        }

        // Pre-carrega samples salvos em RAM em segundo plano sem bloquear abertura
        for (idx, pad) in app.config.sampler.pads.clone().into_iter().enumerate() {
            if let Some(fp) = pad.file_path {
                let p = PathBuf::from(fp);
                if p.is_file() {
                    app.spawn_load_sample_pad(idx, p, false);
                }
            }
        }

        app.refresh_all_views();
        if app.config.auto_analyze_bpm {
            app.enqueue_pending_analysis(120);
        }

        if !app.config.music_folders.is_empty() {
            app.start_folder_scan(app.config.music_folders.clone());
        }

        app
    }

    fn set_banner(&mut self, msg: impl Into<String>, is_error: bool) {
        self.status_banner = Some((msg.into(), is_error, Instant::now()));
    }

    fn save_last_hd_folder(&mut self) {
        self.config.last_hd_folder = self
            .hd_browser
            .current_dir
            .as_ref()
            .map(|p| display_path_string(p));
        let _ = self.config.save();
    }

    fn refresh_tracks(&mut self) {
        if let Ok(tracks) = self.db.search_tracks(&self.search_filter) {
            self.tracks_cache = tracks;
        }
        if let Ok(counts) = self.db.count_tracks() {
            self.total_counts = counts;
        }
    }

    fn refresh_playlists(&mut self) {
        if let Ok(pls) = self.db.list_playlists() {
            self.playlists_cache = pls;
        }
        if let BrowserSelection::Playlist(pid) = self.browser_ui.selection {
            if let Ok(entries) = self.db.get_playlist_tracks(pid) {
                self.playlist_entries_cache = entries;
            }
        } else {
            self.playlist_entries_cache.clear();
        }
        if let Some(auto_pid) = self.automix.active_playlist_id {
            if let Ok(entries) = self.db.get_playlist_tracks(auto_pid) {
                self.automix_entries_cache = entries;
            }
        } else {
            self.automix_entries_cache.clear();
        }
        let valid_side_pid = self
            .sideview_playlist_id
            .filter(|id| self.playlists_cache.iter().any(|p| p.id == *id));
        self.sideview_playlist_id = valid_side_pid
            .or(self.automix.active_playlist_id)
            .or_else(|| self.playlists_cache.first().map(|p| p.id));
        if let Some(spid) = self.sideview_playlist_id {
            self.sideview_playlist_entries =
                self.db.get_playlist_tracks(spid).unwrap_or_default();
        } else {
            self.sideview_playlist_entries.clear();
        }
    }

    fn refresh_all_views(&mut self) {
        self.refresh_tracks();
        self.refresh_playlists();
        self.hd_browser.sync_db_tracks(&self.db);
        // Sync played badge & BPM onto currently loaded decks
        for ui in [&mut self.deck_a_ui, &mut self.deck_b_ui] {
            if let Some(t) = &ui.track
                && let Ok(Some(fresh)) = self.db.get_track(t.id)
            {
                *ui.track.as_mut().unwrap() = fresh;
            }
        }
    }

    fn enqueue_pending_analysis(&self, limit: usize) {
        if let Ok(pending) = self.db.tracks_needing_analysis(limit) {
            self.analyzer.enqueue_batch(pending);
        }
    }

    fn start_folder_scan(&mut self, folders: Vec<String>) {
        if folders.is_empty() {
            return;
        }
        let (tx, rx) = unbounded();
        self.scan_rx = Some(rx);
        self.browser_ui.scan_status = Some("Escaneando pastas...".to_string());
        scan_folders_bg(
            db_path_for(&self.config),
            folders,
            tx,
            self.analyzer.paused_handle(),
        );
    }

    fn is_deck_playing(&self, deck: DeckId) -> bool {
        match deck {
            DeckId::A => {
                self.audio.deck_a.shared.playing.load(Ordering::Acquire)
                    || self.deck_a_ui.video_playing
                    || self.pending_autoplay_a
            }
            DeckId::B => {
                self.audio.deck_b.shared.playing.load(Ordering::Acquire)
                    || self.deck_b_ui.video_playing
                    || self.pending_autoplay_b
            }
        }
    }

    fn deck_has_track(&self, deck: DeckId) -> bool {
        match deck {
            DeckId::A => {
                self.audio.deck_a.shared.has_track.load(Ordering::Acquire)
                    || self.deck_a_ui.is_video_only
                    || self.deck_a_ui.loading
                    || self.deck_a_ui.track.is_some()
            }
            DeckId::B => {
                self.audio.deck_b.shared.has_track.load(Ordering::Acquire)
                    || self.deck_b_ui.is_video_only
                    || self.deck_b_ui.loading
                    || self.deck_b_ui.track.is_some()
            }
        }
    }

    fn request_load_track_to_deck(&mut self, deck: DeckId, track: TrackRecord) {
        if self.is_deck_playing(deck) {
            self.pending_deck_confirm = Some(PendingDeckLoadConfirm { deck, track });
        } else {
            self.load_track_to_deck(deck, track, false);
        }
    }

    fn resolve_drag_track_ref(&mut self, item: DragTrackRef) -> Option<TrackRecord> {
        match item {
            DragTrackRef::LibraryTrack { track } => Some(track),
            DragTrackRef::HdFile { path, db_track, .. } => {
                if let Some(t) = db_track {
                    return Some(t);
                }
                if let Some(existing) = self.hd_browser.find_db_track(&path) {
                    return Some(existing);
                }
                match index_single_file(&self.db, &path) {
                    Ok(track) => {
                        self.hd_browser.update_entry_track(&path, track.clone());
                        Some(track)
                    }
                    Err(e) => {
                        self.set_banner(format!("Erro ao abrir faixa: {e}"), true);
                        None
                    }
                }
            }
        }
    }

    fn add_shortcuts_to_playlist(&mut self, playlist_id: i64, items: Vec<DragTrackRef>) {
        if items.is_empty() {
            return;
        }
        let pl_name = self
            .playlists_cache
            .iter()
            .find(|p| p.id == playlist_id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Playlist".to_string());
        let mut added = 0usize;
        let mut skipped = 0usize;
        let mut failed = 0usize;
        let mut last_title = String::new();
        let mut indexed_any = false;

        for item in items {
            let track = match item {
                DragTrackRef::LibraryTrack { track } => Some(track),
                DragTrackRef::HdFile { path, db_track, .. } => {
                    if let Some(t) = db_track {
                        Some(t)
                    } else if let Some(existing) = self.hd_browser.find_db_track(&path) {
                        Some(existing)
                    } else {
                        match index_single_file(&self.db, &path) {
                            Ok(t) => {
                                self.hd_browser.update_entry_track(&path, t.clone());
                                indexed_any = true;
                                Some(t)
                            }
                            Err(e) => {
                                log::warn!("Falha ao indexar {:?}: {e}", path);
                                failed += 1;
                                None
                            }
                        }
                    }
                }
            };
            if let Some(t) = track {
                last_title = t.title.clone();
                match self.db.add_to_playlist_unique(playlist_id, t.id) {
                    Ok(Some(_)) => added += 1,
                    Ok(None) => skipped += 1,
                    Err(e) => {
                        log::warn!("Falha ao adicionar atalho à playlist: {e}");
                        failed += 1;
                    }
                }
            }
        }

        if indexed_any {
            self.refresh_all_views();
        } else {
            self.refresh_playlists();
        }

        if added == 1 && skipped == 0 && failed == 0 {
            self.set_banner(
                format!("Atalho adicionado em '{pl_name}': {last_title}"),
                false,
            );
        } else if added > 0 {
            let mut msg = format!("{added} atalho(s) adicionado(s) em '{pl_name}'");
            if skipped > 0 {
                msg.push_str(&format!(" ({skipped} já estava(m))"));
            }
            if failed > 0 {
                msg.push_str(&format!(" ({failed} falha(s))"));
            }
            self.set_banner(msg, false);
        } else if skipped > 0 {
            let msg = if skipped == 1 && failed == 0 {
                format!("'{last_title}' já está em '{pl_name}'.")
            } else {
                format!("As músicas já estão em '{pl_name}'.")
            };
            self.set_banner(msg, false);
        } else if failed > 0 {
            self.set_banner(
                format!("Não foi possível adicionar atalho em '{pl_name}'."),
                true,
            );
        }
    }

    fn load_track_auto_deck(&mut self, track: TrackRecord) {
        let a_has = self.deck_has_track(DeckId::A);
        let a_playing = self.is_deck_playing(DeckId::A);
        let b_has = self.deck_has_track(DeckId::B);
        let b_playing = self.is_deck_playing(DeckId::B);

        if let Some(target) = choose_deck_for_double_click(
            a_has,
            a_playing,
            b_has,
            b_playing,
            self.last_loaded_deck,
        ) {
            self.load_track_to_deck(target, track, false);
        } else {
            self.set_banner(
                "Os dois decks estão tocando — pause um deck ou arraste para confirmar.",
                false,
            );
        }
    }

    fn cache_audio_in_ram(&mut self, path: &str, audio: Arc<TrackAudio>) {
        if let Some(pos) = self.audio_ram_cache.iter().position(|(p, _)| p == path) {
            self.audio_ram_cache.remove(pos);
        }
        self.audio_ram_cache.push((path.to_string(), audio));

        const MAX_RAM_CACHED_TRACKS: usize = 10;
        const MAX_RAM_CACHE_BYTES: usize = 256 * 1024 * 1024;
        while self.audio_ram_cache.len() > MAX_RAM_CACHED_TRACKS {
            self.audio_ram_cache.remove(0);
        }
        while self.audio_ram_cache.len() > 1 {
            let total_bytes: usize = self
                .audio_ram_cache
                .iter()
                .map(|(_, a)| a.approx_pcm_bytes())
                .sum();
            if total_bytes <= MAX_RAM_CACHE_BYTES {
                break;
            }
            self.audio_ram_cache.remove(0);
        }
    }

    /// Speculatively pre-decodes a single-clicked audio track into RAM so that
    /// double-clicking or hitting A/B right after loads in ~0ms.
    fn start_prefetch(&mut self, path: &Path, cached_peaks: Option<Vec<u8>>) {
        if is_supported_video_ext(path)
            || self.deck_a_ui.loading
            || self.deck_b_ui.loading
            || self.pending_prefetch_load.is_some()
        {
            return;
        }
        let path_str = canonical_path_string(path);
        if self.audio_ram_cache.iter().any(|(p, _)| p == &path_str) {
            return;
        }
        if self
            .prefetch_in_flight
            .as_ref()
            .is_some_and(|(_, p, _)| p == &path_str)
        {
            return;
        }
        // Only prefetch standard songs (<= 24 MB) to keep RAM & CPU light on Core i3
        const MAX_PREFETCH_FILE_BYTES: u64 = 24 * 1024 * 1024;
        let Ok(meta) = std::fs::metadata(path) else {
            return;
        };
        if meta.len() > MAX_PREFETCH_FILE_BYTES {
            return;
        }

        if let Some((_, _, prev_cancel)) = self.prefetch_in_flight.take() {
            prev_cancel.store(true, Ordering::Relaxed);
        }

        self.prefetch_gen = self.prefetch_gen.wrapping_add(1);
        let prefetch_gen = self.prefetch_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        self.prefetch_in_flight = Some((prefetch_gen, path_str.clone(), Arc::clone(&cancel)));
        let tx = self.prefetch_tx.clone();
        let path_buf = path.to_path_buf();
        let tx_err = self.prefetch_tx.clone();
        let path_err = path_str.clone();
        if std::thread::Builder::new()
            .name("rustdj-prefetch".to_string())
            .spawn(move || {
                let audio = decode_audio_file_cancellable(
                    &path_buf,
                    cached_peaks.as_deref(),
                    Some(cancel.as_ref()),
                )
                .ok()
                .map(Arc::new);
                let _ = tx.send(PrefetchedAudioMsg {
                    prefetch_gen,
                    path: path_str,
                    audio,
                });
            })
            .is_err()
        {
            let _ = tx_err.send(PrefetchedAudioMsg {
                prefetch_gen,
                path: path_err,
                audio: None,
            });
        }
    }

    fn spawn_deck_decode(&mut self, deck: DeckId, generation: u64, track: TrackRecord) {
        // Pause background BPM analysis & folder scan so 100% of CPU & disk goes to loading this deck
        self.analyzer.set_paused(true);

        let cancel = Arc::new(AtomicBool::new(false));
        match deck {
            DeckId::A => self.load_cancel_a = Some(Arc::clone(&cancel)),
            DeckId::B => self.load_cancel_b = Some(Arc::clone(&cancel)),
        }

        let cached_peaks = if track.waveform_peaks.is_empty() {
            None
        } else {
            Some(track.waveform_peaks.clone())
        };
        let tx = self.load_tx.clone();
        let tx_err = self.load_tx.clone();
        let track_err = track.clone();
        if let Err(e) = std::thread::Builder::new()
            .name(format!("rustdj-load-{}", deck.label()))
            .spawn(move || {
                let res = decode_audio_file_cancellable(
                    Path::new(&track.path),
                    cached_peaks.as_deref(),
                    Some(cancel.as_ref()),
                )
                .map(Arc::new)
                .map_err(|e| e.to_string());
                let _ = tx.send(LoadedTrackMsg {
                    deck,
                    generation,
                    track,
                    audio: res,
                });
            })
        {
            let _ = tx_err.send(LoadedTrackMsg {
                deck,
                generation,
                track: track_err,
                audio: Err(format!("Falha ao iniciar decodificação: {e}")),
            });
        }
    }

    fn apply_lufs_gain_to_decks(&self) {
        for (deck, ui) in [
            (&self.audio.deck_a, &self.deck_a_ui),
            (&self.audio.deck_b, &self.deck_b_ui),
        ] {
            let mult = if self.config.auto_lufs_normalize {
                let lufs = ui.track.as_ref().and_then(|t| t.lufs_integrated);
                lufs_gain_multiplier(lufs, self.config.lufs_target)
            } else {
                1.0
            };
            deck.shared.set_lufs_gain(mult);
        }
    }

    fn preserve_other_deck_before_mpv_takeover(&mut self, incoming_deck: DeckId) {
        let other = match incoming_deck {
            DeckId::A => DeckId::B,
            DeckId::B => DeckId::A,
        };
        let (other_was_video_only_playing, other_decoding) = match other {
            DeckId::A => (
                self.deck_a_ui.is_video_only && self.deck_a_ui.video_playing,
                self.load_cancel_a.is_some(),
            ),
            DeckId::B => (
                self.deck_b_ui.is_video_only && self.deck_b_ui.video_playing,
                self.load_cancel_b.is_some(),
            ),
        };
        if !other_was_video_only_playing {
            return;
        }
        let mpv_pos = if self.video_player.active_deck() == Some(other) {
            self.video_player.playback_time().0
        } else {
            0.0
        };
        let other_ui = match other {
            DeckId::A => &mut self.deck_a_ui,
            DeckId::B => &mut self.deck_b_ui,
        };
        if mpv_pos > 0.0 {
            other_ui.video_pos_secs = mpv_pos;
        }
        if other_decoding {
            match other {
                DeckId::A => self.pending_autoplay_a = true,
                DeckId::B => self.pending_autoplay_b = true,
            }
        }
        other_ui.video_playing = false;
    }

    fn finish_deck_load(
        &mut self,
        deck: DeckId,
        track: TrackRecord,
        audio: Arc<TrackAudio>,
        autoplay: bool,
        resume_secs: f64,
    ) {
        let out_sr = self.audio.status.sample_rate;
        let audio_sr = audio.sample_rate;
        let audio_total = audio.total_frames;
        let is_video = is_supported_video_ext(Path::new(&track.path));
        let ui_state = match deck {
            DeckId::A => &mut self.deck_a_ui,
            DeckId::B => &mut self.deck_b_ui,
        };
        ui_state.loading = false;
        ui_state.is_video_only = false;
        ui_state.video_playing = false;
        ui_state.waveform_peaks = audio.waveform_peaks.clone();

        if track.waveform_peaks.is_empty() {
            let _ = self.db.update_track_analysis(
                track.id,
                None,
                &audio.waveform_peaks,
                Some(audio.duration_secs),
            );
        }
        if track.bpm.is_none() || track.lufs_integrated.is_none() {
            self.analyzer
                .enqueue_with_audio(track.id, track.path.clone(), Arc::clone(&audio));
        }

        let deck_handle = self.audio.deck(deck);
        deck_handle.load_track(audio, out_sr);
        let lufs_mult = if self.config.auto_lufs_normalize {
            lufs_gain_multiplier(track.lufs_integrated, self.config.lufs_target)
        } else {
            1.0
        };
        deck_handle.shared.set_lufs_gain(lufs_mult);
        if resume_secs.is_finite() && resume_secs > 0.05 {
            let target = ((resume_secs * audio_sr as f64).round() as u64)
                .min(audio_total.saturating_sub(1));
            deck_handle.seek(target);
        }
        if autoplay {
            deck_handle.play();
        }
        match deck {
            DeckId::A => self.was_audio_playing_a = autoplay,
            DeckId::B => self.was_audio_playing_b = autoplay,
        }

        let defer_mpv = should_defer_video_open(
            deck,
            autoplay,
            self.is_deck_playing(DeckId::A),
            self.is_deck_playing(DeckId::B),
        );
        if is_video {
            if self.video_player.active_deck() == Some(deck) && self.video_player.is_open() {
                // Zero-flicker handoff: mpv is already showing this deck, simply mute it now that
                // AudioEngine is driving audio through ASIO/WASAPI + EQ + VU + LUFS.
                self.video_player.set_deck_mute(deck, true);
                if autoplay {
                    let tempo = self.audio.deck(deck).shared.tempo_ratio();
                    self.video_player
                        .sync_deck(deck, true, resume_secs.max(0.0), tempo);
                }
            } else {
                let other = match deck {
                    DeckId::A => DeckId::B,
                    DeckId::B => DeckId::A,
                };
                let other_owns_active_mpv = self.video_player.is_open()
                    && self.video_player.active_deck() == Some(other)
                    && self.is_deck_playing(other);
                if !defer_mpv
                    && !other_owns_active_mpv
                    && let Err(err) = self.video_player.open_for_deck_at(
                        deck,
                        Path::new(&track.path),
                        true,
                        !autoplay,
                        resume_secs,
                    )
                {
                    self.set_banner(err, true);
                }
            }
        } else if self.video_player.active_deck() == Some(deck) {
            self.video_player.close();
        }
    }

    fn load_track_to_deck(&mut self, deck: DeckId, track: TrackRecord, autoplay: bool) {
        self.last_loaded_deck = Some(deck);
        let is_video = is_supported_video_ext(Path::new(&track.path));
        let defer_mpv = is_video
            && should_defer_video_open(
                deck,
                autoplay,
                self.is_deck_playing(DeckId::A),
                self.is_deck_playing(DeckId::B),
            );

        // Bump per-deck generation and abort any previous in-flight decode on this deck immediately
        let generation = match deck {
            DeckId::A => {
                self.load_gen_a = self.load_gen_a.wrapping_add(1);
                if let Some(prev) = self.load_cancel_a.take() {
                    prev.store(true, Ordering::Relaxed);
                }
                self.pending_autoplay_a = autoplay;
                self.deck_a_is_video = is_video;
                self.load_gen_a
            }
            DeckId::B => {
                self.load_gen_b = self.load_gen_b.wrapping_add(1);
                if let Some(prev) = self.load_cancel_b.take() {
                    prev.store(true, Ordering::Relaxed);
                }
                self.pending_autoplay_b = autoplay;
                self.deck_b_is_video = is_video;
                self.load_gen_b
            }
        };
        if self
            .pending_prefetch_load
            .as_ref()
            .is_some_and(|p| p.deck == deck)
        {
            self.pending_prefetch_load = None;
        }

        let ui_state = match deck {
            DeckId::A => &mut self.deck_a_ui,
            DeckId::B => &mut self.deck_b_ui,
        };
        ui_state.track = Some(track.clone());
        ui_state.waveform_peaks = track.waveform_peaks.clone();
        ui_state.video_pos_secs = 0.0;
        ui_state.video_dur_secs = track.duration_secs;
        ui_state.on_air_secs = 0.0;
        ui_state.marked_played_this_load = false;

        // Instant video path (< 0.1s on reuse): open directly in borderless GPU-accelerated mpv
        // immediately, and simultaneously decode audio into AudioEngine in the background (when
        // audio device is active) for seamless zero-flicker handoff to EQ, VU, LUFS and Key Lock.
        if is_video {
            if self.audio.status.active
                && let Some(pos) = self.audio_ram_cache.iter().position(|(p, _)| p == &track.path)
            {
                let (_, cached_audio) = self.audio_ram_cache.remove(pos);
                self.audio_ram_cache
                    .push((track.path.clone(), Arc::clone(&cached_audio)));
                match deck {
                    DeckId::A => self.pending_autoplay_a = false,
                    DeckId::B => self.pending_autoplay_b = false,
                }
                self.finish_deck_load(deck, track, cached_audio, autoplay, 0.0);
                return;
            }

            self.audio.deck(deck).unload();
            match deck {
                DeckId::A => {
                    self.was_audio_playing_a = false;
                    self.pending_autoplay_a = false;
                }
                DeckId::B => {
                    self.was_audio_playing_b = false;
                    self.pending_autoplay_b = false;
                }
            }
            let ui_state = match deck {
                DeckId::A => &mut self.deck_a_ui,
                DeckId::B => &mut self.deck_b_ui,
            };
            ui_state.loading = false;
            ui_state.is_video_only = true;
            ui_state.video_playing = autoplay;

            if defer_mpv {
                self.set_banner(
                    format!(
                        "Vídeo '{}' pronto no {} (clique em PLAY quando quiser trocar)",
                        track.title,
                        deck.label()
                    ),
                    false,
                );
            } else {
                self.preserve_other_deck_before_mpv_takeover(deck);
                match self.video_player.open_for_deck(
                    deck,
                    Path::new(&track.path),
                    false,
                    !autoplay,
                ) {
                    Ok(()) => {
                        self.set_banner(
                            format!(
                                "Vídeo '{}' pronto no {} (clique em PLAY)",
                                track.title,
                                deck.label()
                            ),
                            false,
                        );
                    }
                    Err(err) => {
                        self.set_banner(err, true);
                    }
                }
            }

            if self.audio.status.active {
                self.spawn_deck_decode(deck, generation, track);
            } else if track.waveform_peaks.is_empty()
                || track.bpm.is_none()
                || track.lufs_integrated.is_none()
            {
                self.analyzer
                    .enqueue_urgent_front(track.id, track.path.clone(), true);
            }
            return;
        }

        ui_state.is_video_only = false;
        ui_state.video_playing = false;
        ui_state.loading = true;

        // Instant 0ms load if this track is already in the RAM LRU cache
        if let Some(pos) = self.audio_ram_cache.iter().position(|(p, _)| p == &track.path) {
            let (_, cached_audio) = self.audio_ram_cache.remove(pos);
            self.audio_ram_cache
                .push((track.path.clone(), Arc::clone(&cached_audio)));
            match deck {
                DeckId::A => self.pending_autoplay_a = false,
                DeckId::B => self.pending_autoplay_b = false,
            }
            self.finish_deck_load(deck, track, cached_audio, autoplay, 0.0);
            return;
        }

        // Reuse in-flight prefetch if it is already decoding this exact file (eliminates duplicate work!)
        if self.pending_prefetch_load.is_none()
            && self
                .prefetch_in_flight
                .as_ref()
                .is_some_and(|(_, p, _)| p == &track.path)
        {
            self.analyzer.set_paused(true);
            match deck {
                DeckId::A => self.pending_autoplay_a = false,
                DeckId::B => self.pending_autoplay_b = false,
            }
            self.pending_prefetch_load = Some(PendingPrefetchLoad {
                deck,
                generation,
                track,
                autoplay,
            });
            return;
        }

        // Cancel unrelated prefetch so 100% of CPU & disk goes to this deck load
        if self.pending_prefetch_load.is_none()
            && let Some((_, _, prev_cancel)) = self.prefetch_in_flight.take()
        {
            prev_cancel.store(true, Ordering::Relaxed);
        }

        self.spawn_deck_decode(deck, generation, track);
    }

    fn spawn_load_sample_pad(&self, pad_idx: usize, path: PathBuf, auto_rename: bool) {
        if pad_idx >= TOTAL_SAMPLER_PADS {
            return;
        }
        let tx = self.sample_load_tx.clone();
        std::thread::spawn(move || {
            let res = decode_audio_file_cancellable(&path, None, None)
                .map(|t| Arc::new(SampleAudio::from_stereo_i16(t.pcm_i16, t.sample_rate)))
                .map_err(|e| e.to_string());
            let _ = tx.send(LoadedSampleMsg {
                pad_idx,
                path,
                auto_rename,
                audio: res,
            });
        });
    }

    fn handle_sampler_actions(&mut self, actions: Vec<SamplerUiAction>) {
        for act in actions {
            match act {
                SamplerUiAction::SaveConfig => {
                    let _ = self.config.save();
                }
                SamplerUiAction::LoadPadFileDialog(pad_idx) => {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Áudio", &["wav", "mp3", "flac", "ogg", "m4a", "aac", "aiff"])
                        .pick_file()
                    {
                        self.spawn_load_sample_pad(pad_idx, path, true);
                    }
                }
                SamplerUiAction::LoadPadFromPath { pad_idx, path } => {
                    self.spawn_load_sample_pad(pad_idx, path, true);
                }
                SamplerUiAction::ClearPad(pad_idx) => {
                    if let Some(pad) = self.config.sampler.pads.get_mut(pad_idx) {
                        pad.file_path = None;
                        pad.name = format!("PAD {}", (pad_idx % PADS_PER_BANK) + 1);
                        pad.trim_start = 0.0;
                        pad.trim_end = 1.0;
                        self.audio.sampler.sync_pad_config(pad_idx, pad);
                    }
                    if pad_idx < self.sampler_ui.pad_waveforms.len() {
                        self.sampler_ui.pad_waveforms[pad_idx] = None;
                    }
                    self.audio.sampler.set_pad_audio(pad_idx, None);
                    let _ = self.config.save();
                }
                SamplerUiAction::OpenPadEditor(pad_idx) => {
                    self.sampler_ui.editor_pad_idx = Some(pad_idx);
                }
                SamplerUiAction::SyncPadParams(pad_idx) => {
                    if let Some(pad) = self.config.sampler.pads.get(pad_idx) {
                        self.audio.sampler.sync_pad_config(pad_idx, pad);
                    }
                }
            }
        }
    }

    fn handle_minimix_actions(&mut self, actions: Vec<MiniMixUiAction>) {
        for act in actions {
            match act {
                MiniMixUiAction::SaveConfig => {
                    let _ = self.config.save();
                }
                MiniMixUiAction::ChannelChanged(idx) => {
                    if let Some(ch) = self.config.minimix.channels.get(idx) {
                        self.audio.minimix.update_channel(idx, ch);
                    }
                }
                MiniMixUiAction::SetAfbNotches(idx) => {
                    if let Some(ch) = self.config.minimix.channels.get(idx) {
                        self.audio.minimix.set_afb_notches(idx, &ch.afb_notches);
                        self.minimix_ui.afb_pending_cmd_until[idx] =
                            Some(Instant::now() + Duration::from_millis(250));
                    }
                }
                MiniMixUiAction::ClearAfbNotches(idx) => {
                    self.audio.minimix.clear_afb_notches(idx);
                    if idx < self.minimix_ui.afb_pending_cmd_until.len() {
                        self.minimix_ui.afb_pending_cmd_until[idx] =
                            Some(Instant::now() + Duration::from_millis(250));
                    }
                }
                MiniMixUiAction::SyncAll => {
                    self.audio.minimix.sync_all(&self.config.minimix);
                }
                MiniMixUiAction::PanicFx => {
                    self.audio.panic_fx_all();
                    self.set_banner("PANIC FX — caudas de reverb/delay cortadas!", false);
                }
                MiniMixUiAction::EnableFlow8Auto => {
                    if !self.audio.asio_scanned {
                        self.audio.rescan_devices(&self.config.audio);
                    }
                    if let Some(flow8) = self
                        .audio
                        .cached_devices
                        .iter()
                        .find(|d| d.is_flow8_like || (d.is_asio && d.max_input_channels >= 8))
                        .cloned()
                    {
                        self.config.audio.preferred_host = Some(flow8.host_name.clone());
                        self.config.audio.device_id = Some(flow8.device_id.clone());
                        self.config.audio.sample_rate = 48_000;
                        self.config.audio.buffer_size = 128;
                        self.config.audio.enable_live_input = true;
                        self.config.audio.routing = if flow8.max_output_channels >= 4 {
                            ChannelRouting::MultiChannel {
                                master_pair: (0, 1),
                                cue_pair: (2, 3),
                            }
                        } else {
                            ChannelRouting::StereoMaster { left: 0, right: 1 }
                        };
                        self.audio.reconfigure(&self.config.audio);
                        let _ = self.config.save();
                        self.set_banner(
                            format!("FLOW 8 configurada: {} (48 kHz / 128 smp)", flow8.display_name),
                            !self.audio.status.active,
                        );
                    } else {
                        self.config.audio.enable_live_input = true;
                        self.audio.reconfigure(&self.config.audio);
                        let _ = self.config.save();
                        self.audio_modal
                            .open_tab(&self.config.audio, SettingsTab::Audio);
                        self.set_banner(
                            "FLOW 8 não detectada — selecione a interface na aba Áudio.",
                            false,
                        );
                    }
                }
                MiniMixUiAction::OpenAudioSettings => {
                    self.audio_modal
                        .open_tab(&self.config.audio, SettingsTab::Audio);
                }
                MiniMixUiAction::SwitchToMiniMixTab => {
                    self.active_main_tab = MainTab::MiniMix;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_sideview_playlist_panel(
        &mut self,
        ui: &mut egui::Ui,
        font_scale: f32,
        allow_drop: bool,
        drag_hover_target: &mut DragHoverTarget,
        playlist_drop_rects: &mut Vec<(i64, egui::Rect)>,
    ) {
        let mut browser_actions: Vec<BrowserAction> = Vec::new();
        let mut dropped_items: Option<(i64, Vec<DragTrackRef>)> = None;
        let mut new_side_pid = self.sideview_playlist_id;

        if self.playlists_cache.is_empty() {
            ui.add_space(12.0);
            ui.label(
                RichText::new("Nenhuma playlist criada ainda.")
                    .size(scaled(11.5, font_scale))
                    .color(TEXT_MUTED),
            );
            ui.add_space(4.0);
            if ui.button("➕ Criar \"Set ao Vivo\"").clicked() {
                browser_actions.push(BrowserAction::CreatePlaylist("Set ao Vivo".to_string()));
            }
            self.handle_browser_actions(browser_actions);
            return;
        }

        let active_pid = self
            .sideview_playlist_id
            .filter(|id| self.playlists_cache.iter().any(|p| p.id == *id))
            .unwrap_or(self.playlists_cache[0].id);
        let active_name = self
            .playlists_cache
            .iter()
            .find(|p| p.id == active_pid)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Playlist".to_string());

        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("sideview_playlist_combo")
                .selected_text(format!("♪ {active_name}"))
                .width((ui.available_width() - 36.0).max(120.0))
                .show_ui(ui, |ui| {
                    for pl in &self.playlists_cache {
                        let lbl = format!("{} ({})", pl.name, pl.track_count);
                        if ui
                            .selectable_value(&mut new_side_pid, Some(pl.id), lbl)
                            .changed()
                        {
                            // Refresh triggered right below
                        }
                    }
                });
            if ui
                .add(Button::new("➕").min_size(Vec2::new(26.0, scaled(22.0, font_scale))))
                .on_hover_text("Nova playlist rápida")
                .clicked()
            {
                let next_n = self.playlists_cache.len() + 1;
                browser_actions.push(BrowserAction::CreatePlaylist(format!("Set {next_n}")));
            }
        });

        ui.add_space(4.0);
        let is_auto_here =
            self.automix.is_active() && self.automix.active_playlist_id == Some(active_pid);
        ui.horizontal(|ui| {
            let auto_lbl = if is_auto_here {
                "⏹ PARAR AUTO"
            } else {
                "▶ AUTO MIX"
            };
            if ui
                .add(
                    Button::new(
                        RichText::new(auto_lbl)
                            .size(scaled(10.5, font_scale))
                            .strong()
                            .color(if is_auto_here {
                                Color32::WHITE
                            } else {
                                DARK_TEXT_ON_ACCENT
                            }),
                    )
                    .fill(if is_auto_here {
                        WARN_RED
                    } else {
                        AUTOMIX_PURPLE
                    })
                    .min_size(Vec2::new(112.0, scaled(24.0, font_scale))),
                )
                .clicked()
            {
                browser_actions.push(BrowserAction::ToggleAutomix(active_pid));
            }
            if is_auto_here
                && ui
                    .add(
                        Button::new(
                            RichText::new("⏭ Mix").size(scaled(10.5, font_scale)).strong(),
                        )
                        .min_size(Vec2::new(62.0, scaled(24.0, font_scale))),
                    )
                    .clicked()
            {
                browser_actions.push(BrowserAction::AutomixMixNow);
            }
        });

        ui.add_space(4.0);
        let drop_h = ui.available_height().max(120.0);
        let is_dragging = allow_drop
            && egui::DragAndDrop::has_payload_of_type::<DraggedTracksPayload>(ui.ctx());
        let os_hover = allow_drop && ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        let ptr = ui.ctx().input(|i| i.pointer.latest_pos());

        let frame_resp = Frame::new()
            .fill(BG_INPUT)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(7.0)
            .inner_margin(5.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height((drop_h - 10.0).max(80.0));
                if self.sideview_playlist_entries.is_empty() {
                    ui.label(
                        RichText::new("Arraste músicas para cá\nou adicione da Biblioteca")
                            .size(scaled(11.0, font_scale))
                            .color(TEXT_MUTED),
                    );
                } else {
                    let count = self.sideview_playlist_entries.len();
                    egui::ScrollArea::vertical()
                        .id_salt("sideview_playlist_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for (idx, entry) in self.sideview_playlist_entries.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    let title = if entry.track.title.trim().is_empty() {
                                        entry.track.path.as_str()
                                    } else {
                                        entry.track.title.as_str()
                                    };
                                    let title_w = (ui.available_width() - 96.0).max(50.0);
                                    let (side_prefix, side_col) = if entry.track.played_in_session {
                                        (format!("✔ {}. {title}", idx + 1), KEY_LOCK_GREEN)
                                    } else if entry.track.play_count > 0 {
                                        (format!("● {}. {title}", idx + 1), WARN_AMBER)
                                    } else {
                                        (format!("{}. {title}", idx + 1), TEXT_PRIMARY)
                                    };
                                    ui.allocate_ui(Vec2::new(title_w, scaled(20.0, font_scale)), |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(side_prefix)
                                                    .size(scaled(10.5, font_scale))
                                                    .color(if entry.track.played_in_session {
                                                        KEY_LOCK_GREEN
                                                    } else if entry.track.play_count > 0 {
                                                        TEXT_PRIMARY
                                                    } else {
                                                        side_col
                                                    }),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(title);
                                    });
                                    if ui
                                        .add(
                                            Button::new(
                                                RichText::new("A")
                                                    .size(scaled(9.5, font_scale))
                                                    .strong()
                                                    .color(DECK_A),
                                            )
                                            .min_size(Vec2::new(18.0, 18.0)),
                                        )
                                        .clicked()
                                    {
                                        browser_actions.push(BrowserAction::LoadTrack {
                                            deck: DeckId::A,
                                            track: Box::new(entry.track.clone()),
                                        });
                                    }
                                    if ui
                                        .add(
                                            Button::new(
                                                RichText::new("B")
                                                    .size(scaled(9.5, font_scale))
                                                    .strong()
                                                    .color(DECK_B),
                                            )
                                            .min_size(Vec2::new(18.0, 18.0)),
                                        )
                                        .clicked()
                                    {
                                        browser_actions.push(BrowserAction::LoadTrack {
                                            deck: DeckId::B,
                                            track: Box::new(entry.track.clone()),
                                        });
                                    }
                                    if ui
                                        .add_enabled(
                                            idx > 0,
                                            Button::new(RichText::new("↑").size(scaled(9.5, font_scale)))
                                                .min_size(Vec2::new(16.0, 18.0)),
                                        )
                                        .clicked()
                                    {
                                        browser_actions.push(BrowserAction::MovePlaylistItem {
                                            playlist_id: active_pid,
                                            from_idx: idx,
                                            to_idx: idx - 1,
                                        });
                                    }
                                    if ui
                                        .add_enabled(
                                            idx + 1 < count,
                                            Button::new(RichText::new("↓").size(scaled(9.5, font_scale)))
                                                .min_size(Vec2::new(16.0, 18.0)),
                                        )
                                        .clicked()
                                    {
                                        browser_actions.push(BrowserAction::MovePlaylistItem {
                                            playlist_id: active_pid,
                                            from_idx: idx,
                                            to_idx: idx + 1,
                                        });
                                    }
                                    if ui
                                        .add(
                                            Button::new(
                                                RichText::new("✕")
                                                    .size(scaled(9.0, font_scale))
                                                    .color(WARN_RED),
                                            )
                                            .min_size(Vec2::new(16.0, 18.0)),
                                        )
                                        .clicked()
                                    {
                                        browser_actions
                                            .push(BrowserAction::RemovePlaylistItem(entry.item_id));
                                    }
                                });
                            }
                        });
                }
            })
            .response;

        playlist_drop_rects.push((active_pid, frame_resp.rect));
        if (is_dragging || os_hover) && ptr.is_some_and(|p| frame_resp.rect.contains(p)) {
            let already_source = egui::DragAndDrop::payload::<DraggedTracksPayload>(ui.ctx())
                .is_some_and(|pl| pl.source_playlist_id == Some(active_pid));
            *drag_hover_target = DragHoverTarget::Playlist {
                name: active_name,
                already_source,
            };
            if is_dragging
                && !already_source
                && ui.ctx().input(|i| i.pointer.primary_released())
                && let Some(payload) =
                    egui::DragAndDrop::take_payload::<DraggedTracksPayload>(ui.ctx())
            {
                dropped_items = Some((active_pid, payload.items.clone()));
            }
        }

        if new_side_pid != self.sideview_playlist_id {
            self.sideview_playlist_id = new_side_pid;
            self.refresh_playlists();
        }
        if let Some((pid, items)) = dropped_items {
            self.add_shortcuts_to_playlist(pid, items);
        }
        if !browser_actions.is_empty() {
            self.handle_browser_actions(browser_actions);
        }
    }

    fn poll_background_events(&mut self) {
        // Sample pad background decode completions
        while let Ok(msg) = self.sample_load_rx.try_recv() {
            if msg.pad_idx >= TOTAL_SAMPLER_PADS {
                continue;
            }
            match msg.audio {
                Ok(audio) => {
                    if msg.pad_idx < self.sampler_ui.pad_waveforms.len() {
                        self.sampler_ui.pad_waveforms[msg.pad_idx] = Some(Arc::clone(&audio));
                    }
                    self.audio.sampler.set_pad_audio(msg.pad_idx, Some(audio));
                    if msg.auto_rename
                        && let Some(pad) = self.config.sampler.pads.get_mut(msg.pad_idx)
                    {
                        pad.file_path = Some(display_path_string(&msg.path));
                        let stem = msg
                            .path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("SAMPLE")
                            .trim();
                        let short: String = stem.chars().take(18).collect();
                        if !short.is_empty() {
                            pad.name = short;
                        }
                        self.audio.sampler.sync_pad_config(msg.pad_idx, pad);
                        let pad_name = pad.name.clone();
                        let _ = self.config.save();
                        self.set_banner(
                            format!(
                                "Sample \"{pad_name}\" carregado no Pad {}",
                                (msg.pad_idx % PADS_PER_BANK) + 1
                            ),
                            false,
                        );
                    }
                }
                Err(err) => {
                    if msg.auto_rename {
                        self.set_banner(format!("Erro ao carregar sample: {err}"), true);
                    }
                }
            }
        }

        // Predictive prefetch completions
        while let Ok(msg) = self.prefetch_rx.try_recv() {
            if let Some(audio) = &msg.audio {
                self.cache_audio_in_ram(&msg.path, Arc::clone(audio));
            }
            let is_current_prefetch = self
                .prefetch_in_flight
                .as_ref()
                .is_some_and(|(g, _, _)| *g == msg.prefetch_gen);
            if !is_current_prefetch {
                continue;
            }
            self.prefetch_in_flight = None;

            if self
                .pending_prefetch_load
                .as_ref()
                .is_some_and(|p| p.track.path == msg.path)
            {
                let pending = self.pending_prefetch_load.take().unwrap();
                let current_gen = match pending.deck {
                    DeckId::A => self.load_gen_a,
                    DeckId::B => self.load_gen_b,
                };
                if pending.generation == current_gen {
                    if let Some(audio) = msg.audio {
                        self.finish_deck_load(
                            pending.deck,
                            pending.track,
                            audio,
                            pending.autoplay,
                            0.0,
                        );
                    } else {
                        match pending.deck {
                            DeckId::A => self.pending_autoplay_a = pending.autoplay,
                            DeckId::B => self.pending_autoplay_b = pending.autoplay,
                        }
                        self.spawn_deck_decode(pending.deck, pending.generation, pending.track);
                    }
                }
            }
        }

        // Track load completions
        while let Ok(msg) = self.load_rx.try_recv() {
            let current_gen = match msg.deck {
                DeckId::A => self.load_gen_a,
                DeckId::B => self.load_gen_b,
            };
            // Discard stale or cancelled loads silently
            if msg.generation != current_gen {
                continue;
            }

            let autoplay = match msg.deck {
                DeckId::A => {
                    self.load_cancel_a = None;
                    let ap = self.pending_autoplay_a;
                    self.pending_autoplay_a = false;
                    ap
                }
                DeckId::B => {
                    self.load_cancel_b = None;
                    let ap = self.pending_autoplay_b;
                    self.pending_autoplay_b = false;
                    ap
                }
            };

            match msg.audio {
                Ok(audio) => {
                    self.cache_audio_in_ram(&msg.track.path, Arc::clone(&audio));
                    let (was_video_playing, resume_secs) = {
                        let ui_state = match msg.deck {
                            DeckId::A => &self.deck_a_ui,
                            DeckId::B => &self.deck_b_ui,
                        };
                        let playing = ui_state.is_video_only && ui_state.video_playing;
                        let pos = if ui_state.is_video_only {
                            if self.video_player.active_deck() == Some(msg.deck) {
                                let t = self.video_player.playback_time().0;
                                if t > 0.0 { t } else { ui_state.video_pos_secs }
                            } else {
                                ui_state.video_pos_secs
                            }
                        } else {
                            0.0
                        };
                        (playing, pos)
                    };
                    self.finish_deck_load(
                        msg.deck,
                        msg.track,
                        audio,
                        autoplay || was_video_playing,
                        resume_secs,
                    );
                }
                Err(err) => {
                    let already_video_only = {
                        let ui_state = match msg.deck {
                            DeckId::A => &mut self.deck_a_ui,
                            DeckId::B => &mut self.deck_b_ui,
                        };
                        ui_state.loading = false;
                        ui_state.is_video_only
                    };

                    if is_supported_video_ext(Path::new(&msg.track.path)) {
                        if already_video_only {
                            // Video container codec unsupported by Symphonia: keep running silently
                            // in mpv fallback mode without flickering or interrupting playback.
                            if msg.track.waveform_peaks.is_empty()
                                || msg.track.bpm.is_none()
                                || msg.track.lufs_integrated.is_none()
                            {
                                self.analyzer.enqueue_urgent_front(
                                    msg.track.id,
                                    msg.track.path.clone(),
                                    true,
                                );
                            }
                        } else {
                            let defer_mpv = should_defer_video_open(
                                msg.deck,
                                autoplay,
                                self.is_deck_playing(DeckId::A),
                                self.is_deck_playing(DeckId::B),
                            );
                            if defer_mpv {
                                let ui_state = match msg.deck {
                                    DeckId::A => &mut self.deck_a_ui,
                                    DeckId::B => &mut self.deck_b_ui,
                                };
                                ui_state.is_video_only = true;
                                ui_state.video_playing = false;
                                self.set_banner(
                                    format!(
                                        "Vídeo '{}' pronto no {} (clique em PLAY quando quiser trocar)",
                                        msg.track.title,
                                        msg.deck.label()
                                    ),
                                    false,
                                );
                            } else {
                                // Video container codec unsupported by Symphonia: open borderless mpv with its own audio
                                self.preserve_other_deck_before_mpv_takeover(msg.deck);
                                match self.video_player.open_for_deck(
                                    msg.deck,
                                    Path::new(&msg.track.path),
                                    false,
                                    false,
                                ) {
                                    Ok(()) => {
                                        self.set_banner(
                                            format!(
                                                "Vídeo '{}' aberto em tela limpa (mpv)",
                                                msg.track.title
                                            ),
                                            false,
                                        );
                                    }
                                    Err(verr) => {
                                        self.set_banner(verr, true);
                                    }
                                }
                            }
                        }
                    } else {
                        self.set_banner(
                            format!("Erro ao carregar '{}': {err}", msg.track.title),
                            true,
                        );
                    }
                }
            }
        }

        // Folder scan progress
        let mut scan_done = false;
        if let Some(rx) = &self.scan_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    ScanProgress::Started { total_dirs } => {
                        self.browser_ui.scan_status =
                            Some(format!("Escaneando {total_dirs} pasta(s)..."));
                    }
                    ScanProgress::ScannedFile { count, current_file } => {
                        self.browser_ui.scan_status =
                            Some(format!("Indexadas {count}: {current_file}"));
                    }
                    ScanProgress::Finished { imported, failed } => {
                        scan_done = true;
                        self.browser_ui.scan_status = Some(if failed > 0 {
                            format!("Pronto: {imported} faixas ({failed} falhas)")
                        } else {
                            format!("Biblioteca pronta: {imported} faixas")
                        });
                    }
                }
            }
        }
        if scan_done {
            self.scan_rx = None;
            self.refresh_all_views();
            if self.config.auto_analyze_bpm {
                self.enqueue_pending_analysis(200);
            }
        }

        // Async HD folder listings (never blocks egui UI thread)
        let _ = self.hd_browser.poll_results();

        // Incremental notify watcher batches (auto-updated / deleted tracks)
        let mut watcher_changed = false;
        while let Ok(batch) = self.folder_watcher.event_rx.try_recv() {
            if batch.updated > 0 || batch.removed > 0 {
                watcher_changed = true;
            }
            if self.config.auto_analyze_bpm && !batch.needs_bpm.is_empty() {
                self.analyzer.enqueue_batch(batch.needs_bpm);
            }
        }
        if watcher_changed {
            self.refresh_all_views();
            if let Some(cur) = self.hd_browser.current_dir.clone() {
                let cur_disp = display_path_string(&cur);
                let inside_watched = self
                    .config
                    .music_folders
                    .iter()
                    .any(|f| cur_disp.starts_with(f));
                if inside_watched {
                    self.hd_browser.navigate_to(cur, false);
                }
            }
        }

        // BPM & LUFS analysis results
        let mut any_analysis = false;
        while let Ok(AnalysisResult {
            track_id,
            bpm,
            peaks,
            duration_secs,
            lufs_integrated,
        }) = self.analyzer.result_rx.try_recv()
        {
            any_analysis = true;
            for ui in [&mut self.deck_a_ui, &mut self.deck_b_ui] {
                if let Some(t) = &mut ui.track
                    && t.id == track_id
                {
                    if let Some(b) = bpm
                        && t.bpm_source != "manual"
                    {
                        t.bpm = Some(b);
                    }
                    if let Some(lufs) = lufs_integrated {
                        t.lufs_integrated = Some(lufs);
                    }
                    if ui.waveform_peaks.is_empty() && !peaks.is_empty() {
                        ui.waveform_peaks = peaks.clone();
                    }
                    if t.duration_secs <= 0.0 && duration_secs > 0.0 {
                        t.duration_secs = duration_secs;
                    }
                    if ui.is_video_only && ui.video_dur_secs <= 0.0 && duration_secs > 0.0 {
                        ui.video_dur_secs = duration_secs;
                    }
                }
            }
        }
        if any_analysis {
            self.refresh_all_views();
            self.apply_lufs_gain_to_decks();
        }
    }

    fn deck_snapshot(&self, id: DeckId) -> DeckSnapshot {
        let (handle, ui) = match id {
            DeckId::A => (&self.audio.deck_a, &self.deck_a_ui),
            DeckId::B => (&self.audio.deck_b, &self.deck_b_ui),
        };
        let s = &handle.shared;
        DeckSnapshot {
            has_track: s.has_track.load(Ordering::Acquire) && !ui.loading,
            playing: s.playing.load(Ordering::Acquire),
            finished: s.track_finished.load(Ordering::Acquire),
            duration_secs: s.duration_secs(),
            remaining_secs: s.remaining_secs(),
            bpm: ui.track.as_ref().and_then(|t| t.bpm),
            tempo_ratio: s.tempo_ratio(),
            track_id: ui.track.as_ref().map(|t| t.id),
        }
    }

    fn update_on_air_played_tracking(&mut self, dt_secs: f32) {
        let xf = self.audio.mixer.crossfader();
        let (ga, gb) = equal_power_crossfade(xf);
        let master = self.audio.mixer.master_vol();

        let (a_playing, a_gain, a_dur) = if self.deck_a_ui.is_video_only {
            let dur = if self.deck_a_ui.video_dur_secs > 0.0 {
                self.deck_a_ui.video_dur_secs
            } else {
                self.deck_a_ui
                    .track
                    .as_ref()
                    .map(|t| t.duration_secs)
                    .unwrap_or(0.0)
            };
            (self.deck_a_ui.video_playing, 1.0, dur)
        } else {
            (
                self.audio.deck_a.shared.playing.load(Ordering::Acquire),
                self.audio.deck_a.shared.volume() * ga * master,
                self.audio.deck_a.shared.duration_secs(),
            )
        };
        let (b_playing, b_gain, b_dur) = if self.deck_b_ui.is_video_only {
            let dur = if self.deck_b_ui.video_dur_secs > 0.0 {
                self.deck_b_ui.video_dur_secs
            } else {
                self.deck_b_ui
                    .track
                    .as_ref()
                    .map(|t| t.duration_secs)
                    .unwrap_or(0.0)
            };
            (self.deck_b_ui.video_playing, 1.0, dur)
        } else {
            (
                self.audio.deck_b.shared.playing.load(Ordering::Acquire),
                self.audio.deck_b.shared.volume() * gb * master,
                self.audio.deck_b.shared.duration_secs(),
            )
        };

        let checks = [
            (DeckId::A, a_playing, a_gain, a_dur),
            (DeckId::B, b_playing, b_gain, b_dur),
        ];

        let mut marked_any = false;
        for (id, playing, audible_gain, dur) in checks {
            let ui = match id {
                DeckId::A => &mut self.deck_a_ui,
                DeckId::B => &mut self.deck_b_ui,
            };
            if playing && audible_gain > 0.05 && !ui.marked_played_this_load {
                ui.on_air_secs += dt_secs;
                let threshold = if dur > 5.0 {
                    self.config
                        .played_threshold_secs
                        .min((dur as f32) * 0.35)
                        .max(3.0)
                } else {
                    self.config.played_threshold_secs
                };
                if ui.on_air_secs >= threshold
                    && let Some(track) = &mut ui.track
                {
                    let tid = track.id;
                    if let Err(err) = self.db.mark_played(tid) {
                        log::warn!("Erro ao marcar faixa como tocada: {err}");
                    } else {
                        track.played_in_session = true;
                        track.play_count += 1;
                        ui.marked_played_this_load = true;
                        marked_any = true;
                    }
                }
            }
        }
        if marked_any {
            self.refresh_all_views();
        }
    }

    fn apply_automix_actions(&mut self, actions: Vec<AutomixAction>) {
        for act in actions {
            match act {
                AutomixAction::LoadTrack {
                    deck,
                    track,
                    queue_index,
                } => {
                    self.automix.current_queue_index = Some(queue_index);
                    self.load_track_to_deck(deck, *track, false);
                }
                AutomixAction::PlayDeck(deck) => {
                    let loading = match deck {
                        DeckId::A => self.deck_a_ui.loading,
                        DeckId::B => self.deck_b_ui.loading,
                    };
                    if loading {
                        match deck {
                            DeckId::A => self.pending_autoplay_a = true,
                            DeckId::B => self.pending_autoplay_b = true,
                        }
                    } else {
                        self.audio.deck(deck).play();
                    }
                }
                AutomixAction::PauseDeck(deck) => {
                    self.audio.deck(deck).pause();
                }
                AutomixAction::SetCrossfader(pos) => {
                    self.audio.mixer.set_crossfader(pos);
                }
                AutomixAction::SetTempo { deck, ratio } => {
                    let handle = self.audio.deck(deck);
                    let kl = handle.shared.key_lock.load(Ordering::Acquire);
                    handle.set_tempo(ratio, kl);
                }
                AutomixAction::MarkPlayed(track_id) => {
                    let _ = self.db.mark_played(track_id);
                    self.refresh_all_views();
                }
                AutomixAction::StopAutomix(reason) => {
                    self.automix.stop();
                    self.automix_entries_cache.clear();
                    self.set_banner(reason, false);
                }
            }
        }
    }

    fn handle_deck_action(&mut self, deck: DeckId, act: DeckUiAction) {
        match act {
            DeckUiAction::UpdateTrackBpm { track_id, new_bpm } => {
                if self.db.update_track_bpm(track_id, Some(new_bpm), "manual").is_ok() {
                    for ui in [&mut self.deck_a_ui, &mut self.deck_b_ui] {
                        if let Some(t) = &mut ui.track
                            && t.id == track_id
                        {
                            t.bpm = Some(new_bpm);
                            t.bpm_source = "manual".to_string();
                        }
                    }
                    self.refresh_all_views();
                }
            }
            DeckUiAction::SyncToOtherDeck => {
                let (my_base, other_live) = match deck {
                    DeckId::A => (
                        self.deck_a_ui.track.as_ref().and_then(|t| t.bpm),
                        self.deck_b_ui
                            .track
                            .as_ref()
                            .and_then(|t| t.bpm)
                            .map(|b| b * self.audio.deck_b.shared.tempo_ratio() as f64),
                    ),
                    DeckId::B => (
                        self.deck_b_ui.track.as_ref().and_then(|t| t.bpm),
                        self.deck_a_ui
                            .track
                            .as_ref()
                            .and_then(|t| t.bpm)
                            .map(|b| b * self.audio.deck_a.shared.tempo_ratio() as f64),
                    ),
                };
                if let (Some(src), Some(target)) = (my_base, other_live) {
                    let ratio = compute_sync_ratio(target, src);
                    let handle = self.audio.deck(deck);
                    let kl = handle.shared.key_lock.load(Ordering::Acquire);
                    handle.set_tempo(ratio, kl);
                }
            }
            DeckUiAction::Seeked(secs) => {
                self.video_player.seek_deck(deck, secs);
            }
            DeckUiAction::VideoTogglePlay => {
                let (playing, start_pos, track_path) = match deck {
                    DeckId::A => (
                        self.deck_a_ui.video_playing,
                        self.deck_a_ui.video_pos_secs,
                        self.deck_a_ui.track.as_ref().map(|t| t.path.clone()),
                    ),
                    DeckId::B => (
                        self.deck_b_ui.video_playing,
                        self.deck_b_ui.video_pos_secs,
                        self.deck_b_ui.track.as_ref().map(|t| t.path.clone()),
                    ),
                };
                if playing
                    && (!self.video_player.is_open()
                        || self.video_player.active_deck() != Some(deck))
                    && let Some(path_str) = track_path
                {
                    self.preserve_other_deck_before_mpv_takeover(deck);
                    if let Err(err) = self.video_player.open_for_deck_at(
                        deck,
                        Path::new(&path_str),
                        false,
                        false,
                        start_pos,
                    ) {
                        self.set_banner(err, true);
                    }
                } else {
                    let tempo = self.audio.deck(deck).shared.tempo_ratio();
                    self.video_player.sync_deck(deck, playing, 0.0, tempo);
                }
            }
            DeckUiAction::Stopped => {
                self.video_player.stop_deck(deck);
            }
            DeckUiAction::DropTrack(item) => {
                if let Some(track) = self.resolve_drag_track_ref(item) {
                    self.request_load_track_to_deck(deck, track);
                }
            }
        }
    }

    fn handle_browser_actions(&mut self, actions: Vec<BrowserAction>) {
        for act in actions {
            match act {
                BrowserAction::AddMusicFolder => {
                    if let Some(folder) = rfd::FileDialog::new()
                        .set_title("Escolher pasta de músicas")
                        .pick_folder()
                    {
                        let s = folder.to_string_lossy().to_string();
                        if !self.config.music_folders.contains(&s) {
                            self.config.music_folders.push(s.clone());
                            let _ = self.config.save();
                            self.folder_watcher
                                .update_folders(self.config.music_folders.clone());
                        }
                        self.start_folder_scan(vec![s]);
                    }
                }
                BrowserAction::RescanFolders => {
                    if self.config.music_folders.is_empty() {
                        self.set_banner("Adicione uma pasta de músicas primeiro (+ Pasta).", false);
                    } else {
                        self.start_folder_scan(self.config.music_folders.clone());
                    }
                }
                BrowserAction::AnalyzePendingBpms => {
                    self.enqueue_pending_analysis(500);
                    let p = self.analyzer.pending_count();
                    if p == 0 {
                        self.set_banner("Todas as músicas já possuem BPM analisado!", false);
                    } else {
                        self.set_banner(format!("Analisando BPM de {p} músicas em segundo plano..."), false);
                    }
                }
                BrowserAction::ResetSessionPlayed => {
                    if self.db.reset_session_played().is_ok() {
                        self.deck_a_ui.marked_played_this_load = false;
                        self.deck_b_ui.marked_played_this_load = false;
                        self.refresh_all_views();
                        self.set_banner("Nova sessão iniciada: marcações ✔ limpas.", false);
                    }
                }
                BrowserAction::PruneMissingTracks => {
                    match self.db.prune_missing_tracks() {
                        Ok(removed) => {
                            let before_folders = self.config.music_folders.len();
                            self.config
                                .music_folders
                                .retain(|f| Path::new(f).is_dir());
                            if self.config.music_folders.len() != before_folders {
                                let _ = self.config.save();
                                self.folder_watcher
                                    .update_folders(self.config.music_folders.clone());
                            }
                            self.refresh_all_views();
                            if removed > 0 {
                                self.set_banner(
                                    format!(
                                        "Limpeza concluída: {removed} faixa(s) movida(s)/ausente(s) removida(s)."
                                    ),
                                    false,
                                );
                            } else {
                                self.set_banner(
                                    "Todas as faixas da biblioteca existem no disco.",
                                    false,
                                );
                            }
                        }
                        Err(e) => {
                            self.set_banner(format!("Erro ao limpar faixas ausentes: {e}"), true);
                        }
                    }
                }
                BrowserAction::ClearLibraryCache => {
                    self.analyzer.clear_pending();
                    if let Some((_, _, cancel)) = self.prefetch_in_flight.take() {
                        cancel.store(true, Ordering::Relaxed);
                    }
                    self.pending_prefetch_load = None;
                    self.audio_ram_cache.clear();
                    self.scan_rx = None;
                    self.browser_ui.scan_status = None;
                    self.deck_a_ui.marked_played_this_load = false;
                    self.deck_b_ui.marked_played_this_load = false;

                    match self.db.clear_library_cache() {
                        Ok(removed) => {
                            self.config.music_folders.clear();
                            let _ = self.config.save();
                            self.folder_watcher.update_folders(Vec::new());
                            self.refresh_all_views();
                            self.set_banner(
                                format!(
                                    "Cache limpo ({removed} faixas removidas). Adicione a nova pasta de músicas."
                                ),
                                false,
                            );
                        }
                        Err(e) => {
                            self.set_banner(format!("Erro ao limpar cache: {e}"), true);
                        }
                    }
                }
                BrowserAction::SelectLibrary | BrowserAction::SearchChanged => {
                    self.refresh_tracks();
                }
                BrowserAction::SelectHardDrive => {
                    self.hd_browser.sync_db_tracks(&self.db);
                }
                BrowserAction::SelectPlaylist => {
                    self.browser_ui.selected_playlist_item_ids.clear();
                    self.browser_ui.last_selected_playlist_idx = None;
                    self.refresh_playlists();
                }
                BrowserAction::HdNavigate(path) => {
                    self.browser_ui.selected_hd_paths.clear();
                    self.browser_ui.last_selected_hd_idx = None;
                    self.hd_browser.navigate_to(path, true);
                    self.save_last_hd_folder();
                }
                BrowserAction::HdGoUp => {
                    self.browser_ui.selected_hd_paths.clear();
                    self.browser_ui.last_selected_hd_idx = None;
                    self.hd_browser.go_up();
                    self.save_last_hd_folder();
                }
                BrowserAction::HdGoBack => {
                    self.browser_ui.selected_hd_paths.clear();
                    self.browser_ui.last_selected_hd_idx = None;
                    self.hd_browser.go_back();
                    self.save_last_hd_folder();
                }
                BrowserAction::HdRefresh => {
                    self.hd_browser.refresh();
                }
                BrowserAction::HdToggleExpand(path) => {
                    self.hd_browser.toggle_expand(&path);
                }
                BrowserAction::HdImportCurrentFolder => {
                    if let Some(dir) = self.hd_browser.current_dir.clone() {
                        let s = display_path_string(&dir);
                        if !self.config.music_folders.contains(&s) {
                            self.config.music_folders.push(s.clone());
                            let _ = self.config.save();
                            self.folder_watcher
                                .update_folders(self.config.music_folders.clone());
                        }
                        self.start_folder_scan(vec![s]);
                    }
                }
                BrowserAction::HdIndexFolder(path) => {
                    let s = display_path_string(&path);
                    let folder_name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&s)
                        .to_string();
                    if !self.config.music_folders.contains(&s) {
                        self.config.music_folders.push(s.clone());
                        let _ = self.config.save();
                        self.folder_watcher
                            .update_folders(self.config.music_folders.clone());
                    }
                    self.start_folder_scan(vec![s]);
                    self.set_banner(
                        format!("Pasta '{folder_name}' guardada na busca e cache!"),
                        false,
                    );
                }
                BrowserAction::HdRemoveSavedFolder(folder_str) => {
                    self.config.music_folders.retain(|f| f != &folder_str);
                    let _ = self.config.save();
                    self.folder_watcher
                        .update_folders(self.config.music_folders.clone());
                    self.set_banner("Pasta removida dos atalhos salvos.", false);
                }
                BrowserAction::HdLoadFile { deck, path } => {
                    if let Some(existing) = self.hd_browser.find_db_track(&path) {
                        self.request_load_track_to_deck(deck, existing);
                    } else {
                        match index_single_file(&self.db, &path) {
                            Ok(track) => {
                                self.hd_browser.update_entry_track(&path, track.clone());
                                self.request_load_track_to_deck(deck, track);
                            }
                            Err(e) => self.set_banner(format!("Erro ao abrir faixa: {e}"), true),
                        }
                    }
                }
                BrowserAction::HdLoadFileAuto { path } => {
                    if let Some(existing) = self.hd_browser.find_db_track(&path) {
                        self.load_track_auto_deck(existing);
                    } else {
                        match index_single_file(&self.db, &path) {
                            Ok(track) => {
                                self.hd_browser.update_entry_track(&path, track.clone());
                                self.load_track_auto_deck(track);
                            }
                            Err(e) => self.set_banner(format!("Erro ao abrir faixa: {e}"), true),
                        }
                    }
                }
                BrowserAction::PrefetchTrack { path, cached_peaks } => {
                    self.start_prefetch(&path, cached_peaks);
                    // Promote selected track to urgent BPM priority if its BPM isn't analyzed yet
                    if !is_supported_video_ext(&path) {
                        let canon = canonical_path_string(&path);
                        if let Ok(Some(t)) = self.db.get_track_by_path(&canon)
                            && t.bpm.is_none()
                        {
                            self.analyzer.enqueue_urgent(t.id, t.path, false);
                        }
                    }
                }
                BrowserAction::HdAddFileToPlaylist { playlist_id, path } => {
                    match index_single_file(&self.db, &path) {
                        Ok(track) => {
                            if self.db.add_to_playlist(playlist_id, track.id).is_ok() {
                                self.refresh_all_views();
                                self.set_banner(
                                    format!("Adicionada à playlist: {}", track.title),
                                    false,
                                );
                            }
                        }
                        Err(e) => self.set_banner(format!("Erro ao adicionar faixa: {e}"), true),
                    }
                }
                BrowserAction::CreatePlaylist(name) => {
                    match self.db.create_playlist(&name) {
                        Ok(pid) => {
                            self.browser_ui.selection = BrowserSelection::Playlist(pid);
                            self.browser_ui.target_playlist_id = Some(pid);
                            self.refresh_playlists();
                        }
                        Err(e) => self.set_banner(format!("Erro ao criar playlist: {e}"), true),
                    }
                }
                BrowserAction::RenamePlaylist(pid, new_name) => {
                    if let Err(e) = self.db.rename_playlist(pid, &new_name) {
                        self.set_banner(format!("Erro ao renomear: {e}"), true);
                    } else {
                        self.refresh_playlists();
                    }
                }
                BrowserAction::DeletePlaylist(pid) => {
                    if self.automix.active_playlist_id == Some(pid) {
                        self.automix.stop();
                    }
                    self.browser_ui.selected_playlist_item_ids.clear();
                    self.browser_ui.last_selected_playlist_idx = None;
                    let _ = self.db.delete_playlist(pid);
                    self.refresh_playlists();
                }
                BrowserAction::ImportM3u8 => {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Importar Playlist M3U / M3U8")
                        .add_filter("Playlist M3U", &["m3u", "m3u8"])
                        .pick_file()
                    {
                        let name = path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("Importada")
                            .to_string();
                        match self.db.import_m3u8(&name, &path) {
                            Ok(pid) => {
                                self.browser_ui.selection = BrowserSelection::Playlist(pid);
                                self.browser_ui.target_playlist_id = Some(pid);
                                self.refresh_all_views();
                                self.set_banner(format!("Playlist '{name}' importada."), false);
                            }
                            Err(e) => self.set_banner(format!("Erro ao importar: {e}"), true),
                        }
                    }
                }
                BrowserAction::ExportM3u8(pid) => {
                    let default_name = self
                        .playlists_cache
                        .iter()
                        .find(|p| p.id == pid)
                        .map(|p| format!("{}.m3u8", p.name))
                        .unwrap_or_else(|| "playlist.m3u8".to_string());
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Exportar Playlist M3U8")
                        .set_file_name(&default_name)
                        .add_filter("M3U8", &["m3u8"])
                        .save_file()
                    {
                        match self.db.export_m3u8(pid, &path) {
                            Ok(()) => self.set_banner("Playlist exportada com sucesso.", false),
                            Err(e) => self.set_banner(format!("Erro ao exportar: {e}"), true),
                        }
                    }
                }
                BrowserAction::LoadTrack { deck, track } => {
                    self.request_load_track_to_deck(deck, *track);
                }
                BrowserAction::LoadTrackAuto { track } => {
                    self.load_track_auto_deck(*track);
                }
                BrowserAction::AddToPlaylist {
                    playlist_id,
                    track_id,
                } => {
                    if self.db.add_to_playlist(playlist_id, track_id).is_ok() {
                        self.refresh_playlists();
                    }
                }
                BrowserAction::DropTracksToPlaylist { playlist_id, items } => {
                    self.add_shortcuts_to_playlist(playlist_id, items);
                }
                BrowserAction::RemovePlaylistItem(item_id) => {
                    if self.db.remove_playlist_item(item_id).is_ok() {
                        self.refresh_playlists();
                    }
                }
                BrowserAction::MovePlaylistItem {
                    playlist_id,
                    from_idx,
                    to_idx,
                } => {
                    if self
                        .db
                        .move_playlist_item(playlist_id, from_idx, to_idx)
                        .is_ok()
                    {
                        self.refresh_playlists();
                    }
                }
                BrowserAction::ShufflePlaylist(pid) => {
                    if self.db.shuffle_playlist(pid).is_ok() {
                        self.refresh_playlists();
                    }
                }
                BrowserAction::ClearPlaylist(pid) => {
                    if self.automix.active_playlist_id == Some(pid) {
                        self.automix.stop();
                    }
                    self.browser_ui.selected_playlist_item_ids.clear();
                    self.browser_ui.last_selected_playlist_idx = None;
                    let _ = self.db.clear_playlist(pid);
                    self.refresh_playlists();
                }
                BrowserAction::ToggleAutomix(pid) => {
                    if self.automix.is_active() && self.automix.active_playlist_id == Some(pid) {
                        self.automix.stop();
                        self.automix_entries_cache.clear();
                        self.set_banner("Modo Auto desativado.", false);
                    } else {
                        let entries = self.db.get_playlist_tracks(pid).unwrap_or_default();
                        self.automix_entries_cache = entries;
                        let snap_a = self.deck_snapshot(DeckId::A);
                        let snap_b = self.deck_snapshot(DeckId::B);
                        let xf = self.audio.mixer.crossfader();
                        let acts = self.automix.start(
                            pid,
                            &self.automix_entries_cache,
                            0,
                            &snap_a,
                            &snap_b,
                            xf,
                            &self.config.automix,
                        );
                        self.apply_automix_actions(acts);
                    }
                }
                BrowserAction::AutomixMixNow => {
                    self.automix.trigger_mix_now();
                }
                BrowserAction::SaveAutomixConfig => {
                    let _ = self.config.save();
                }
            }
        }
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        if let Some(actual) = ctx.input(|i| i.viewport().fullscreen) {
            self.is_fullscreen = actual;
        }
        self.is_fullscreen = !self.is_fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.is_fullscreen));
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if let Some(actual) = ctx.input(|i| i.viewport().fullscreen) {
            self.is_fullscreen = actual;
        }
        if self.audio_modal.is_capturing_shortcut() || self.pending_deck_confirm.is_some() {
            return;
        }

        let sc = self.config.shortcuts.clone();

        // Always process key releases for HOLD sampler pads so they never stick
        let bank_base = self.config.sampler.active_bank.min(3) * PADS_PER_BANK;
        for (i, &action) in ShortcutAction::SAMPLE_PADS.iter().enumerate() {
            if shortcut_released(ctx, action.get(&sc)) {
                self.audio.sampler.release_pad(bank_base + i);
            }
        }

        // Global shortcuts (work even when search input is focused)
        for action in [
            ShortcutAction::ToggleFullscreen,
            ShortcutAction::OpenSettings,
            ShortcutAction::FocusSearch,
        ] {
            if shortcut_triggered(ctx, action.get(&sc)) {
                self.trigger_shortcut_action(ctx, action);
                return;
            }
        }

        if ctx.wants_keyboard_input()
            || self.audio_modal.open
            || self.pending_deck_confirm.is_some()
            || self.sampler_ui.editor_pad_idx.is_some()
        {
            return;
        }

        for &action in ShortcutAction::ALL {
            if matches!(
                action,
                ShortcutAction::ToggleFullscreen
                    | ShortcutAction::OpenSettings
                    | ShortcutAction::FocusSearch
            ) {
                continue;
            }
            if shortcut_triggered(ctx, action.get(&sc)) {
                self.trigger_shortcut_action(ctx, action);
            }
        }
    }

    fn nudge_deck_pitch(&mut self, deck: DeckId, delta: f32) {
        let range = match deck {
            DeckId::A => self.deck_a_ui.pitch_range_pct,
            DeckId::B => self.deck_b_ui.pitch_range_pct,
        };
        let max_delta = range / 100.0;
        let min_r = (1.0 - max_delta).max(0.5);
        let max_r = (1.0 + max_delta).min(2.0);
        let handle = self.audio.deck(deck);
        let kl = handle.shared.key_lock.load(Ordering::Acquire);
        let cur = handle.shared.tempo_ratio();
        let next = (cur + delta).clamp(min_r, max_r);
        handle.set_tempo(next, kl);
    }

    fn trigger_shortcut_action(&mut self, ctx: &egui::Context, action: ShortcutAction) {
        match action {
            ShortcutAction::DeckAPlay => {
                if self.deck_a_ui.is_video_only {
                    self.deck_a_ui.video_playing = !self.deck_a_ui.video_playing;
                    self.handle_deck_action(DeckId::A, DeckUiAction::VideoTogglePlay);
                } else {
                    self.audio.deck_a.toggle_play();
                }
            }
            ShortcutAction::DeckACue => {
                if self.deck_a_ui.is_video_only {
                    self.deck_a_ui.video_playing = false;
                    self.deck_a_ui.video_pos_secs = 0.0;
                    self.handle_deck_action(DeckId::A, DeckUiAction::Stopped);
                } else {
                    self.audio.deck_a.jump_to_cue_and_pause();
                }
            }
            ShortcutAction::DeckAStop => {
                if self.deck_a_ui.is_video_only {
                    self.deck_a_ui.video_playing = false;
                    self.deck_a_ui.video_pos_secs = 0.0;
                } else {
                    self.audio.deck_a.pause();
                    self.audio.deck_a.seek(0);
                }
                self.handle_deck_action(DeckId::A, DeckUiAction::Stopped);
            }
            ShortcutAction::DeckASetCue => {
                self.audio.deck_a.set_cue_here();
            }
            ShortcutAction::DeckASync => {
                self.handle_deck_action(DeckId::A, DeckUiAction::SyncToOtherDeck);
            }
            ShortcutAction::DeckAPfl => {
                let cur = self.audio.deck_a.shared.pfl_cue.load(Ordering::Acquire);
                self.audio
                    .deck_a
                    .shared
                    .pfl_cue
                    .store(!cur, Ordering::Release);
            }
            ShortcutAction::DeckAKeyLock => {
                let kl = self.audio.deck_a.shared.key_lock.load(Ordering::Acquire);
                let ratio = self.audio.deck_a.shared.tempo_ratio();
                self.audio.deck_a.set_tempo(ratio, !kl);
            }
            ShortcutAction::DeckAPitchDown => self.nudge_deck_pitch(DeckId::A, -0.005),
            ShortcutAction::DeckAPitchUp => self.nudge_deck_pitch(DeckId::A, 0.005),
            ShortcutAction::DeckAPitchReset => {
                let kl = self.audio.deck_a.shared.key_lock.load(Ordering::Acquire);
                self.audio.deck_a.set_tempo(1.0, kl);
            }
            ShortcutAction::DeckBPlay => {
                if self.deck_b_ui.is_video_only {
                    self.deck_b_ui.video_playing = !self.deck_b_ui.video_playing;
                    self.handle_deck_action(DeckId::B, DeckUiAction::VideoTogglePlay);
                } else {
                    self.audio.deck_b.toggle_play();
                }
            }
            ShortcutAction::DeckBCue => {
                if self.deck_b_ui.is_video_only {
                    self.deck_b_ui.video_playing = false;
                    self.deck_b_ui.video_pos_secs = 0.0;
                    self.handle_deck_action(DeckId::B, DeckUiAction::Stopped);
                } else {
                    self.audio.deck_b.jump_to_cue_and_pause();
                }
            }
            ShortcutAction::DeckBStop => {
                if self.deck_b_ui.is_video_only {
                    self.deck_b_ui.video_playing = false;
                    self.deck_b_ui.video_pos_secs = 0.0;
                } else {
                    self.audio.deck_b.pause();
                    self.audio.deck_b.seek(0);
                }
                self.handle_deck_action(DeckId::B, DeckUiAction::Stopped);
            }
            ShortcutAction::DeckBSetCue => {
                self.audio.deck_b.set_cue_here();
            }
            ShortcutAction::DeckBSync => {
                self.handle_deck_action(DeckId::B, DeckUiAction::SyncToOtherDeck);
            }
            ShortcutAction::DeckBPfl => {
                let cur = self.audio.deck_b.shared.pfl_cue.load(Ordering::Acquire);
                self.audio
                    .deck_b
                    .shared
                    .pfl_cue
                    .store(!cur, Ordering::Release);
            }
            ShortcutAction::DeckBKeyLock => {
                let kl = self.audio.deck_b.shared.key_lock.load(Ordering::Acquire);
                let ratio = self.audio.deck_b.shared.tempo_ratio();
                self.audio.deck_b.set_tempo(ratio, !kl);
            }
            ShortcutAction::DeckBPitchDown => self.nudge_deck_pitch(DeckId::B, -0.005),
            ShortcutAction::DeckBPitchUp => self.nudge_deck_pitch(DeckId::B, 0.005),
            ShortcutAction::DeckBPitchReset => {
                let kl = self.audio.deck_b.shared.key_lock.load(Ordering::Acquire);
                self.audio.deck_b.set_tempo(1.0, kl);
            }
            ShortcutAction::CrossfaderA => self.audio.mixer.set_crossfader(-1.0),
            ShortcutAction::CrossfaderCenter => self.audio.mixer.set_crossfader(0.0),
            ShortcutAction::CrossfaderB => self.audio.mixer.set_crossfader(1.0),
            ShortcutAction::FocusSearch => {
                self.browser_ui.selection = BrowserSelection::Library;
                self.browser_ui.focus_search_requested = true;
            }
            ShortcutAction::ToggleFullscreen => self.toggle_fullscreen(ctx),
            ShortcutAction::OpenSettings => {
                if self.audio_modal.open {
                    self.audio_modal.open = false;
                } else {
                    self.audio_modal.open_with(&self.config.audio);
                }
            }
            ShortcutAction::SamplePad1 => self
                .audio
                .sampler
                .press_pad(self.config.sampler.active_bank.min(3) * PADS_PER_BANK),
            ShortcutAction::SamplePad2 => self
                .audio
                .sampler
                .press_pad(self.config.sampler.active_bank.min(3) * PADS_PER_BANK + 1),
            ShortcutAction::SamplePad3 => self
                .audio
                .sampler
                .press_pad(self.config.sampler.active_bank.min(3) * PADS_PER_BANK + 2),
            ShortcutAction::SamplePad4 => self
                .audio
                .sampler
                .press_pad(self.config.sampler.active_bank.min(3) * PADS_PER_BANK + 3),
            ShortcutAction::SamplePad5 => self
                .audio
                .sampler
                .press_pad(self.config.sampler.active_bank.min(3) * PADS_PER_BANK + 4),
            ShortcutAction::SamplePad6 => self
                .audio
                .sampler
                .press_pad(self.config.sampler.active_bank.min(3) * PADS_PER_BANK + 5),
            ShortcutAction::SamplePad7 => self
                .audio
                .sampler
                .press_pad(self.config.sampler.active_bank.min(3) * PADS_PER_BANK + 6),
            ShortcutAction::SamplePad8 => self
                .audio
                .sampler
                .press_pad(self.config.sampler.active_bank.min(3) * PADS_PER_BANK + 7),
            ShortcutAction::SampleStopAll => {
                self.audio.sampler.stop_all();
            }
            ShortcutAction::ToggleMicTel => {
                let idx = self
                    .config
                    .minimix
                    .primary_mic_channel
                    .min(self.config.minimix.channels.len().saturating_sub(1));
                if let Some(ch) = self.config.minimix.channels.get_mut(idx) {
                    ch.phone_enabled = !ch.phone_enabled;
                    self.audio.minimix.update_channel(idx, ch);
                    let _ = self.config.save();
                }
            }
            ShortcutAction::ToggleMicDuck => {
                let idx = self
                    .config
                    .minimix
                    .primary_mic_channel
                    .min(self.config.minimix.channels.len().saturating_sub(1));
                if let Some(ch) = self.config.minimix.channels.get_mut(idx) {
                    ch.duck_enabled = !ch.duck_enabled;
                    self.audio.minimix.update_channel(idx, ch);
                    let _ = self.config.save();
                }
            }
            ShortcutAction::PanicFx => {
                self.audio.panic_fx_all();
                self.set_banner("PANIC FX ativado!", false);
            }
        }
    }

    fn reference_bpm_for_filter(&self) -> Option<f64> {
        let a_playing = self.audio.deck_a.shared.playing.load(Ordering::Relaxed)
            || self.deck_a_ui.video_playing;
        let b_playing = self.audio.deck_b.shared.playing.load(Ordering::Relaxed)
            || self.deck_b_ui.video_playing;
        let a_live = self
            .deck_a_ui
            .track
            .as_ref()
            .and_then(|t| t.bpm)
            .map(|b| b * self.audio.deck_a.shared.tempo_ratio() as f64);
        let b_live = self
            .deck_b_ui
            .track
            .as_ref()
            .and_then(|t| t.bpm)
            .map(|b| b * self.audio.deck_b.shared.tempo_ratio() as f64);

        if a_playing && !b_playing {
            a_live.or(b_live)
        } else if b_playing && !a_playing {
            b_live.or(a_live)
        } else {
            a_live.or(b_live)
        }
    }
}

impl eframe::App for RustDjApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt_secs = (now - self.last_frame_at).as_secs_f32().clamp(0.0, 0.25);
        self.last_frame_at = now;

        self.handle_shortcuts(ctx);
        self.poll_background_events();
        let any_deck_loading = self.deck_a_ui.loading
            || self.deck_b_ui.loading
            || self.load_cancel_a.is_some()
            || self.load_cancel_b.is_some();
        let now_playing_a = self.audio.deck_a.shared.playing.load(Ordering::Acquire);
        let now_playing_b = self.audio.deck_b.shared.playing.load(Ordering::Acquire);
        let any_deck_playing = now_playing_a
            || now_playing_b
            || self.deck_a_ui.video_playing
            || self.deck_b_ui.video_playing;
        self.analyzer
            .set_playback_state(any_deck_loading, any_deck_playing);
        if let Some(msg) = self.audio.poll_recovery(&self.config.audio) {
            self.set_banner(msg, !self.audio.status.active);
        }

        let xf = self.audio.mixer.crossfader();
        // Rising-edge opener for deferred video decks that already handed off audio to AudioEngine:
        // when the user clicks PLAY on the deferred deck, open mpv muted at its current audio position.
        for (deck, was, now, deck_is_video) in [
            (
                DeckId::A,
                self.was_audio_playing_a,
                now_playing_a,
                self.deck_a_is_video,
            ),
            (
                DeckId::B,
                self.was_audio_playing_b,
                now_playing_b,
                self.deck_b_is_video,
            ),
        ] {
            let (is_video_only, track_path) = match deck {
                DeckId::A => (
                    self.deck_a_ui.is_video_only,
                    self.deck_a_ui.track.as_ref().map(|t| t.path.clone()),
                ),
                DeckId::B => (
                    self.deck_b_ui.is_video_only,
                    self.deck_b_ui.track.as_ref().map(|t| t.path.clone()),
                ),
            };
            let other_deck = match deck {
                DeckId::A => DeckId::B,
                DeckId::B => DeckId::A,
            };
            let xf_favors_other = match deck {
                DeckId::A => xf >= 0.85,
                DeckId::B => xf <= -0.85,
            };
            let other_locked_on_screen = self.video_player.is_open()
                && self.video_player.active_deck() == Some(other_deck)
                && self.is_deck_playing(other_deck)
                && xf_favors_other;
            if !was
                && now
                && deck_is_video
                && !is_video_only
                && !other_locked_on_screen
                && (!self.video_player.is_open() || self.video_player.active_deck() != Some(deck))
                && let Some(path_str) = track_path
            {
                self.preserve_other_deck_before_mpv_takeover(deck);
                let start_pos = self.audio.deck(deck).shared.position_secs();
                if let Err(err) = self.video_player.open_for_deck_at(
                    deck,
                    Path::new(&path_str),
                    true,
                    false,
                    start_pos,
                ) {
                    self.set_banner(err, true);
                }
            }
        }
        self.was_audio_playing_a = now_playing_a;
        self.was_audio_playing_b = now_playing_b;

        let (xf_ga, xf_gb) = equal_power_crossfade(xf);
        let master_vol_live = self.audio.mixer.master_vol();

        if let Some(vdeck) = self.video_player.active_deck() {
            let (vpos, vdur, veof) = self.video_player.playback_time();
            let mut persist_dur: Option<(i64, f64, Vec<u8>)> = None;
            let (is_video_only, mut playing) = {
                let ui = match vdeck {
                    DeckId::A => &mut self.deck_a_ui,
                    DeckId::B => &mut self.deck_b_ui,
                };
                if ui.is_video_only {
                    ui.video_pos_secs = vpos;
                    if vdur > 0.0 {
                        ui.video_dur_secs = vdur;
                        if let Some(t) = &mut ui.track
                            && t.duration_secs <= 0.0
                        {
                            t.duration_secs = vdur;
                            persist_dur = Some((t.id, vdur, t.waveform_peaks.clone()));
                        }
                    }
                    if veof && ui.video_playing {
                        ui.video_playing = false;
                    }
                }
                (ui.is_video_only, ui.video_playing)
            };
            if let Some((tid, dur, peaks)) = persist_dur {
                let _ = self.db.update_track_analysis(tid, None, &peaks, Some(dur));
            }
            let shared = &self.audio.deck(vdeck).shared;
            if is_video_only {
                let xf_gain = match vdeck {
                    DeckId::A => xf_ga,
                    DeckId::B => xf_gb,
                };
                let eff_vol =
                    shared.volume() * xf_gain * master_vol_live * shared.lufs_gain();
                self.video_player.set_deck_volume(vdeck, eff_vol);
            } else {
                playing = shared.playing.load(Ordering::Acquire);
            }
            let pos = shared.position_secs();
            let tempo = shared.tempo_ratio();
            self.video_player.sync_deck(vdeck, playing, pos, tempo);
        }
        let a_va = self.deck_a_is_video && !self.deck_a_ui.is_video_only && now_playing_a;
        let b_va = self.deck_b_is_video && !self.deck_b_ui.is_video_only && now_playing_b;
        if let Some(target) = choose_active_video_deck_for_dual_play(
            self.video_player.active_deck(),
            a_va,
            b_va,
            xf,
        ) && self.video_player.active_deck() != Some(target)
        {
            let target_path = match target {
                DeckId::A => self.deck_a_ui.track.as_ref().map(|t| t.path.clone()),
                DeckId::B => self.deck_b_ui.track.as_ref().map(|t| t.path.clone()),
            };
            if let Some(path_str) = target_path {
                let start_pos = self.audio.deck(target).shared.position_secs();
                if let Err(err) = self.video_player.open_for_deck_at(
                    target,
                    Path::new(&path_str),
                    true,
                    false,
                    start_pos,
                ) {
                    self.set_banner(err, true);
                }
            }
        }
        self.update_on_air_played_tracking(dt_secs);

        // Compute effective VU peaks & LUFS (real AudioEngine values, with smooth waveform-envelope
        // fallback only while a video is temporarily running in `is_video_only` mode).
        let decay_peak = (-dt_secs / 0.16).exp();
        let update_fb = |prev: f32, ui: &DeckUiState, ch_gain: f32| -> f32 {
            let target = if ui.is_video_only && ui.video_playing {
                let peaks = if !ui.waveform_peaks.is_empty() {
                    ui.waveform_peaks.as_slice()
                } else {
                    ui.track
                        .as_ref()
                        .map(|t| t.waveform_peaks.as_slice())
                        .unwrap_or(&[])
                };
                let dur = if ui.video_dur_secs > 0.0 {
                    ui.video_dur_secs
                } else {
                    ui.track.as_ref().map(|t| t.duration_secs).unwrap_or(0.0)
                };
                estimate_fallback_video_level(peaks, ui.video_pos_secs, dur, ch_gain)
            } else {
                0.0
            };
            let next = if target > prev { target } else { prev * decay_peak };
            if next < 1e-4 { 0.0 } else { next }
        };
        let gain_a_ch =
            self.audio.deck_a.shared.volume() * self.audio.deck_a.shared.lufs_gain();
        let gain_b_ch =
            self.audio.deck_b.shared.volume() * self.audio.deck_b.shared.lufs_gain();
        self.fallback_peak_a = update_fb(self.fallback_peak_a, &self.deck_a_ui, gain_a_ch);
        self.fallback_peak_b = update_fb(self.fallback_peak_b, &self.deck_b_ui, gain_b_ch);

        let fb_master =
            ((self.fallback_peak_a * xf_ga + self.fallback_peak_b * xf_gb) * master_vol_live)
                .clamp(0.0, 1.0);
        let p_target = if fb_master > 0.001 {
            (fb_master as f64) * (fb_master as f64)
        } else {
            0.0
        };
        let prev_pm = if self.fallback_lufs_m <= -59.5 {
            0.0
        } else {
            10.0_f64.powf((self.fallback_lufs_m as f64 + 0.691) / 10.0)
        };
        let prev_ps = if self.fallback_lufs_s <= -59.5 {
            0.0
        } else {
            10.0_f64.powf((self.fallback_lufs_s as f64 + 0.691) / 10.0)
        };
        let next_pm = prev_pm + (1.0 - (-dt_secs as f64 / 0.40).exp()) * (p_target - prev_pm);
        let next_ps = prev_ps + (1.0 - (-dt_secs as f64 / 3.00).exp()) * (p_target - prev_ps);
        self.fallback_lufs_m = if next_pm <= 1e-6 {
            -60.0
        } else {
            (-0.691 + 10.0 * next_pm.log10()).clamp(-60.0, 0.0) as f32
        };
        self.fallback_lufs_s = if next_ps <= 1e-6 {
            -60.0
        } else {
            (-0.691 + 10.0 * next_ps.log10()).clamp(-60.0, 0.0) as f32
        };

        let (ae_a_l, ae_a_r) = self.audio.deck_a.shared.peaks();
        let (ae_b_l, ae_b_r) = self.audio.deck_b.shared.peaks();
        let (ae_ml, ae_mr) = self.audio.mixer.master_peaks();
        let (ae_lufs_m, ae_lufs_s) = self.audio.mixer.master_lufs();
        let eff_peak_a = (
            ae_a_l.max(self.fallback_peak_a),
            ae_a_r.max(self.fallback_peak_a),
        );
        let eff_peak_b = (
            ae_b_l.max(self.fallback_peak_b),
            ae_b_r.max(self.fallback_peak_b),
        );
        let eff_master_peaks = (ae_ml.max(fb_master), ae_mr.max(fb_master));
        let eff_master_lufs = (
            ae_lufs_m.max(self.fallback_lufs_m),
            ae_lufs_s.max(self.fallback_lufs_s),
        );

        if self.automix.is_active() {
            let snap_a = self.deck_snapshot(DeckId::A);
            let snap_b = self.deck_snapshot(DeckId::B);
            let acts = self.automix.tick(
                dt_secs,
                &self.automix_entries_cache,
                &snap_a,
                &snap_b,
                &self.config.automix,
            );
            self.apply_automix_actions(acts);
        }

        // Auto-expire banner after 5s
        if let Some((_, _, at)) = &self.status_banner
            && at.elapsed() > Duration::from_secs(5)
        {
            self.status_banner = None;
        }

        let font_scale = self.config.ui_font_scale.clamp(0.85, 1.35);
        if ctx.theme() != egui::Theme::Dark {
            apply_studio_theme(ctx, font_scale);
        }

        if let Some(bpm) = self.reference_bpm_for_filter() {
            self.audio.set_live_bpm(bpm as f32);
        }

        let afb_rev = self.audio.minimix.shared.afb_revision();
        if afb_rev != self.minimix_ui.last_afb_rev {
            self.minimix_ui.last_afb_rev = afb_rev;
            let snaps = self.audio.minimix.shared.read_afb_notches();
            let now = Instant::now();
            let mut any_saved = false;
            for (i, ch) in self.config.minimix.channels.iter_mut().enumerate() {
                if i >= snaps.len() {
                    continue;
                }
                let next: Vec<_> = snaps[i].iter().flatten().copied().collect();
                if let Some(until) = self.minimix_ui.afb_pending_cmd_until[i] {
                    if next == ch.afb_notches || now >= until {
                        self.minimix_ui.afb_pending_cmd_until[i] = None;
                    } else {
                        continue;
                    }
                }
                if ch.afb_notches != next {
                    ch.afb_notches = next;
                    any_saved = true;
                }
            }
            if any_saved {
                let _ = self.config.save();
            }
        }

        // Top bar (responsive for 1280x720 / 1366x768)
        egui::TopBottomPanel::top("top_header")
            .frame(
                Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .inner_margin(Vec2::new(8.0, 5.0)),
            )
            .show(ctx, |ui| {
                let compact_bar = ui.available_width() < 1380.0;
                ui.spacing_mut().item_spacing.x = if compact_bar { 4.0 } else { 6.0 };
                ui.spacing_mut().button_padding = if compact_bar {
                    Vec2::new(6.0, 3.0)
                } else {
                    Vec2::new(8.0, 4.0)
                };
                let top_btn_h = scaled(24.0, font_scale);
                let mut master_vol = self.audio.mixer.master_vol();
                let mut cue_vol = self.audio.mixer.cue_vol();
                let (m_peak_l, m_peak_r) = eff_master_peaks;

                ui.horizontal_centered(|ui| {
                    ui.add(
                        egui::Image::new(&self.logo_tex)
                            .fit_to_exact_size(Vec2::splat(top_btn_h + 2.0)),
                    )
                    .on_hover_text(concat!("RustDJ v", env!("CARGO_PKG_VERSION")));
                    if !compact_bar {
                        ui.label(
                            RichText::new("RustDJ")
                                .size(scaled(16.0, font_scale))
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        ui.label(
                            RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                                .size(scaled(10.5, font_scale))
                                .color(TEXT_MUTED),
                        );
                    }

                    // Top bar: EXATAMENTE 2 abas principais
                    for (tab, label, accent) in [
                        (MainTab::DjDecks, if compact_bar { "DECKS" } else { "DJ DECKS" }, DECK_A),
                        (MainTab::MiniMix, if compact_bar { "FLOW 8" } else { "MINI MIX FLOW 8" }, KEY_LOCK_GREEN),
                    ] {
                        let active = self.active_main_tab == tab;
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(label)
                                        .size(scaled(11.0, font_scale))
                                        .strong()
                                        .color(if active {
                                            DARK_TEXT_ON_ACCENT
                                        } else {
                                            TEXT_PRIMARY
                                        }),
                                )
                                .fill(if active { accent } else { BG_ELEVATED })
                                .min_size(Vec2::new(0.0, top_btn_h)),
                            )
                            .clicked()
                        {
                            self.active_main_tab = tab;
                        }
                    }

                    // Master & Headphone Cue controls
                    Frame::new()
                        .fill(BG_INPUT)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .corner_radius(7.0)
                        .inner_margin(Vec2::new(5.0, 2.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                if ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(if compact_bar { "MST" } else { "MASTER" })
                                                .size(scaled(11.0, font_scale))
                                                .strong()
                                                .color(TEXT_PRIMARY),
                                        )
                                        .sense(Sense::click()),
                                    )
                                    .on_hover_text("Duplo clique para resetar Master para 100%")
                                    .double_clicked()
                                {
                                    master_vol = 1.0;
                                    self.audio.mixer.set_master_vol(1.0);
                                }
                                ui.spacing_mut().slider_width = if compact_bar { 52.0 } else { 64.0 };
                                let m_resp = ui
                                    .add(
                                        Slider::new(&mut master_vol, 0.0..=1.25)
                                            .show_value(false)
                                            .step_by(0.01),
                                    )
                                    .on_hover_text("Volume Master (duplo clique = 100%)");
                                if slider_reset_on_double_click(ui, &m_resp, &mut master_vol, 1.0) {
                                    self.audio.mixer.set_master_vol(master_vol);
                                }
                                if ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(format!(
                                                "{:>3}%",
                                                (master_vol * 100.0).round() as i32
                                            ))
                                            .size(scaled(11.0, font_scale))
                                            .monospace()
                                            .color(TEXT_MUTED),
                                        )
                                        .sense(Sense::click()),
                                    )
                                    .on_hover_text("Duplo clique para resetar Master para 100%")
                                    .double_clicked()
                                {
                                    master_vol = 1.0;
                                    self.audio.mixer.set_master_vol(1.0);
                                }
                                draw_vu_meter_horizontal(
                                    ui,
                                    m_peak_l,
                                    m_peak_r,
                                    if compact_bar { 32.0 } else { 40.0 },
                                    scaled(14.0, font_scale),
                                );

                                ui.separator();

                                if ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(if compact_bar { "🎧" } else { "🎧 FONE" })
                                                .size(scaled(11.0, font_scale))
                                                .strong()
                                                .color(TEXT_MUTED),
                                        )
                                        .sense(Sense::click()),
                                    )
                                    .on_hover_text("Duplo clique para resetar Fone para 100%")
                                    .double_clicked()
                                {
                                    cue_vol = 1.0;
                                    self.audio.mixer.set_cue_vol(1.0);
                                }
                                ui.spacing_mut().slider_width = if compact_bar { 46.0 } else { 54.0 };
                                let c_resp = ui
                                    .add(
                                        Slider::new(&mut cue_vol, 0.0..=1.25)
                                            .show_value(false)
                                            .step_by(0.01),
                                    )
                                    .on_hover_text("Volume do Fone PFL (duplo clique = 100%)");
                                if slider_reset_on_double_click(ui, &c_resp, &mut cue_vol, 1.0) {
                                    self.audio.mixer.set_cue_vol(cue_vol);
                                }
                                if ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(format!(
                                                "{:>3}%",
                                                (cue_vol * 100.0).round() as i32
                                            ))
                                            .size(scaled(11.0, font_scale))
                                            .monospace()
                                            .color(TEXT_MUTED),
                                        )
                                        .sense(Sense::click()),
                                    )
                                    .on_hover_text("Duplo clique para resetar Fone para 100%")
                                    .double_clicked()
                                {
                                    cue_vol = 1.0;
                                    self.audio.mixer.set_cue_vol(1.0);
                                }
                            });
                        });

                    // Auto-LUFS Normalize quick toggle (-14 LUFS default)
                    let auto_lufs = self.config.auto_lufs_normalize;
                    let lufs_lbl = if compact_bar {
                        format!("{:.0} LUFS", self.config.lufs_target)
                    } else {
                        format!("Auto {:.0} LUFS", self.config.lufs_target)
                    };
                    if ui
                        .add(
                            Button::new(
                                RichText::new(lufs_lbl)
                                    .size(scaled(10.5, font_scale))
                                    .strong()
                                    .color(if auto_lufs {
                                        DARK_TEXT_ON_ACCENT
                                    } else {
                                        TEXT_MUTED
                                    }),
                            )
                            .fill(if auto_lufs {
                                KEY_LOCK_GREEN
                            } else {
                                BG_ELEVATED
                            })
                            .min_size(Vec2::new(0.0, top_btn_h)),
                        )
                        .on_hover_text(
                            "Normalizar automaticamente o volume das faixas para o alvo LUFS",
                        )
                        .clicked()
                    {
                        self.config.auto_lufs_normalize = !auto_lufs;
                        let _ = self.config.save();
                        self.apply_lufs_gain_to_decks();
                    }

                    if self.automix.is_active() {
                        draw_pill(
                            ui,
                            &format!("AUTO: {}", self.automix.status_text()),
                            AUTOMIX_PURPLE,
                            Color32::from_rgba_unmultiplied(185, 104, 255, 38),
                            Some(AUTOMIX_PURPLE),
                            scaled(11.0, font_scale),
                        );
                    }

                    // Compact live mic quick strip (MIC 1, TEL, DUCK, PANIC FX)
                    let pm_idx = self
                        .config
                        .minimix
                        .primary_mic_channel
                        .min(self.config.minimix.channels.len().saturating_sub(1));
                    let (tel_on, duck_on) = self
                        .config
                        .minimix
                        .channels
                        .get(pm_idx)
                        .map(|c| (c.phone_enabled, c.duck_enabled))
                        .unwrap_or((false, false));
                    let mic_live = self.audio.status.input_active;
                    Frame::new()
                        .fill(BG_INPUT)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .corner_radius(7.0)
                        .inner_margin(Vec2::new(4.0, 2.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                ui.spacing_mut().button_padding = Vec2::new(5.0, 2.0);
                                ui.label(
                                    RichText::new(if mic_live {
                                        format!("● M{}", pm_idx + 1)
                                    } else {
                                        format!("○ M{}", pm_idx + 1)
                                    })
                                    .size(scaled(10.0, font_scale))
                                    .strong()
                                    .color(if mic_live {
                                        KEY_LOCK_GREEN
                                    } else {
                                        TEXT_MUTED
                                    }),
                                )
                                .on_hover_text(format!("Canal principal MIC {} do Mini Mix FLOW 8", pm_idx + 1));
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new("TEL")
                                                .size(scaled(10.0, font_scale))
                                                .strong()
                                                .color(if tel_on {
                                                    DARK_TEXT_ON_ACCENT
                                                } else {
                                                    WARN_AMBER
                                                }),
                                        )
                                        .fill(if tel_on { WARN_AMBER } else { BG_ELEVATED })
                                        .min_size(Vec2::new(0.0, top_btn_h - 4.0)),
                                    )
                                    .on_hover_text(format!(
                                        "Voz de Telefone no MIC {} (atalho: {})",
                                        pm_idx + 1,
                                        self.config.shortcuts.toggle_mic_tel.display_label()
                                    ))
                                    .clicked()
                                    && let Some(ch) = self.config.minimix.channels.get_mut(pm_idx)
                                {
                                    ch.phone_enabled = !ch.phone_enabled;
                                    self.audio.minimix.update_channel(pm_idx, ch);
                                    let _ = self.config.save();
                                }
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new("DUCK")
                                                .size(scaled(10.0, font_scale))
                                                .strong()
                                                .color(if duck_on {
                                                    DARK_TEXT_ON_ACCENT
                                                } else {
                                                    AUTOMIX_PURPLE
                                                }),
                                        )
                                        .fill(if duck_on {
                                            AUTOMIX_PURPLE
                                        } else {
                                            BG_ELEVATED
                                        })
                                        .min_size(Vec2::new(0.0, top_btn_h - 4.0)),
                                    )
                                    .on_hover_text(format!(
                                        "Auto-Ducking no MIC {} (atalho: {})",
                                        pm_idx + 1,
                                        self.config.shortcuts.toggle_mic_duck.display_label()
                                    ))
                                    .clicked()
                                    && let Some(ch) = self.config.minimix.channels.get_mut(pm_idx)
                                {
                                    ch.duck_enabled = !ch.duck_enabled;
                                    self.audio.minimix.update_channel(pm_idx, ch);
                                    let _ = self.config.save();
                                }
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new(if compact_bar { "PANIC" } else { "PANIC FX" })
                                                .size(scaled(9.8, font_scale))
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(crate::ui::theme::WARN_RED_BTN)
                                        .min_size(Vec2::new(0.0, top_btn_h - 4.0)),
                                    )
                                    .on_hover_text(format!(
                                        "Corta reverb/delay instantaneamente (atalho: {})",
                                        self.config.shortcuts.panic_fx.display_label()
                                    ))
                                    .clicked()
                                {
                                    self.audio.panic_fx_all();
                                    self.set_banner(
                                        "PANIC FX — caudas de reverb/delay cortadas!",
                                        false,
                                    );
                                }
                            });
                        });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let fs_label = if compact_bar {
                            if self.is_fullscreen { "⛶" } else { "⛶" }
                        } else if self.is_fullscreen {
                            "Sair Tela Cheia"
                        } else {
                            "Tela Cheia"
                        };
                        let fs_fill = if self.is_fullscreen {
                            DECK_A
                        } else {
                            BG_ELEVATED
                        };
                        let fs_col = if self.is_fullscreen {
                            DARK_TEXT_ON_ACCENT
                        } else {
                            TEXT_PRIMARY
                        };
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(fs_label)
                                        .size(scaled(12.0, font_scale))
                                        .strong()
                                        .color(fs_col),
                                )
                                .fill(fs_fill)
                                .min_size(Vec2::new(top_btn_h + 2.0, top_btn_h)),
                            )
                            .on_hover_text(format!(
                                "Alternar Tela Cheia (atalho: {})",
                                self.config.shortcuts.toggle_fullscreen.display_label()
                            ))
                            .clicked()
                        {
                            self.toggle_fullscreen(ctx);
                        }

                        if ui
                            .add(
                                Button::new(
                                    RichText::new("⚙")
                                        .size(scaled(14.5, font_scale))
                                        .strong(),
                                )
                                .min_size(Vec2::new(top_btn_h + 4.0, top_btn_h)),
                            )
                            .on_hover_text(format!(
                                "Configurações — Áudio, Atalhos, Geral e Biblioteca (atalho: {})",
                                self.config.shortcuts.open_settings.display_label()
                            ))
                            .clicked()
                        {
                            self.audio_modal.open_with(&self.config.audio);
                        }

                        // Compact audio driver status pill
                        let st = &self.audio.status;
                        let (pill_col, pill_txt, pill_tip) = if st.active {
                            let host = if st.is_asio { "ASIO" } else { st.host_name.as_str() };
                            let sr_txt = if st.sample_rate % 1000 == 0 {
                                format!("{}k", st.sample_rate / 1000)
                            } else {
                                format!("{:.1}k", st.sample_rate as f32 / 1000.0)
                            };
                            let in_suffix = if st.input_active {
                                format!(" • {}IN", st.input_channels)
                            } else {
                                String::new()
                            };
                            let col = if st.is_asio { KEY_LOCK_GREEN } else { DECK_A };
                            (
                                col,
                                format!("{host} {sr_txt}{in_suffix}"),
                                format!(
                                    "{host}: {} ({} Hz • {:.1} ms{} )\nClique para abrir aba Áudio",
                                    st.device_name,
                                    st.sample_rate,
                                    st.latency_ms,
                                    if st.input_active {
                                        format!(" • {} IN", st.input_channels)
                                    } else {
                                        String::new()
                                    }
                                ),
                            )
                        } else {
                            (
                                WARN_RED,
                                "Offline".to_string(),
                                "Dispositivo de áudio offline — clique para configurar".to_string(),
                            )
                        };
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(pill_txt)
                                        .size(scaled(11.0, font_scale))
                                        .color(pill_col),
                                )
                                .fill(BG_ELEVATED)
                                .min_size(Vec2::new(0.0, top_btn_h)),
                            )
                            .on_hover_text(pill_tip)
                            .clicked()
                        {
                            self.audio_modal
                                .open_tab(&self.config.audio, SettingsTab::Audio);
                        }

                        // Font scale quick control: A- [100%] A+ (rendered right-to-left)
                        let mut new_scale: Option<f32> = None;
                        if ui
                            .add_enabled(
                                font_scale < 1.34,
                                Button::new(
                                    RichText::new("A+")
                                        .size(scaled(11.0, font_scale))
                                        .strong(),
                                )
                                .min_size(Vec2::new(24.0, top_btn_h)),
                            )
                            .on_hover_text("Aumentar tamanho das letras")
                            .clicked()
                        {
                            new_scale = Some((font_scale + 0.08).clamp(0.85, 1.35));
                        }

                        let pct_label = format!("{}%", (font_scale * 100.0).round() as i32);
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(pct_label)
                                        .size(scaled(10.5, font_scale))
                                        .monospace()
                                        .color(TEXT_MUTED),
                                )
                                .fill(BG_ELEVATED)
                                .min_size(Vec2::new(34.0, top_btn_h)),
                            )
                            .on_hover_text("Clique para voltar ao tamanho padrão (100%)")
                            .clicked()
                        {
                            new_scale = Some(1.0);
                        }

                        if ui
                            .add_enabled(
                                font_scale > 0.86,
                                Button::new(
                                    RichText::new("A-")
                                        .size(scaled(11.0, font_scale))
                                        .strong(),
                                )
                                .min_size(Vec2::new(24.0, top_btn_h)),
                            )
                            .on_hover_text("Diminuir tamanho das letras")
                            .clicked()
                        {
                            new_scale = Some((font_scale - 0.08).clamp(0.85, 1.35));
                        }

                        if let Some(s) = new_scale {
                            self.config.ui_font_scale = (s * 100.0).round() / 100.0;
                            apply_studio_theme(ctx, self.config.ui_font_scale);
                            let _ = self.config.save();
                        }
                    });
                });
            });

        // Dedicated slim bottom status bar so error/info messages never hide behind top bar controls
        if let Some((msg, is_err, _)) = self.status_banner.clone() {
            egui::TopBottomPanel::bottom("status_banner_bar")
                .frame(
                    Frame::new()
                        .fill(if is_err {
                            Color32::from_rgb(56, 20, 20)
                        } else {
                            Color32::from_rgb(16, 44, 28)
                        })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if is_err { WARN_RED } else { KEY_LOCK_GREEN },
                        ))
                        .inner_margin(Vec2::new(10.0, 4.0)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        let col = if is_err {
                            crate::ui::theme::DECK_B_TEXT
                        } else {
                            KEY_LOCK_GREEN
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(&msg)
                                    .size(scaled(12.0, font_scale))
                                    .strong()
                                    .color(col),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&msg);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(Button::new(RichText::new("✖").size(10.5)).frame(false))
                                .clicked()
                            {
                                self.status_banner = None;
                            }
                        });
                    });
                });
        }

        let modal_open = self.audio_modal.open
            || self.pending_deck_confirm.is_some()
            || self.sampler_ui.editor_pad_idx.is_some();
        let allow_drop = !modal_open && self.active_main_tab == MainTab::DjDecks;
        let mut drag_hover_target = DragHoverTarget::None;
        let mut playlist_drop_rects: Vec<(i64, egui::Rect)> = Vec::new();
        let mut pad_drop_rects: Vec<(usize, egui::Rect)> = Vec::new();
        let mut deck_a_rect = egui::Rect::NOTHING;
        let mut deck_b_rect = egui::Rect::NOTHING;

        // Main central workspace
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG_MAIN).inner_margin(8.0))
            .show(ctx, |ui| {
                if self.active_main_tab == MainTab::MiniMix {
                    let mm_actions = draw_minimix_tab(
                        ui,
                        &self.audio,
                        &self.config.audio,
                        &mut self.config.minimix,
                        &mut self.minimix_ui,
                        font_scale,
                    );
                    self.handle_minimix_actions(mm_actions);
                    return;
                }

                // Upper DJ Console: Deck A | Mixer | Deck B
                let a_live = self
                    .deck_a_ui
                    .track
                    .as_ref()
                    .and_then(|t| t.bpm)
                    .map(|b| b * self.audio.deck_a.shared.tempo_ratio() as f64);
                let b_live = self
                    .deck_b_ui
                    .track
                    .as_ref()
                    .and_then(|t| t.bpm)
                    .map(|b| b * self.audio.deck_b.shared.tempo_ratio() as f64);

                let auto_trig = if self.automix.is_active() {
                    Some(self.config.automix.trigger_remaining_secs)
                } else {
                    None
                };

                let total_w = ui.available_width();
                let mixer_w = scaled(376.0, font_scale.max(1.0))
                    .min(440.0)
                    .min((total_w * 0.34).max(300.0));
                let console_h = scaled(248.0, font_scale.max(1.0));
                let deck_w = ((total_w - mixer_w - 16.0) * 0.5).max(280.0);

                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(deck_w, console_h),
                        Layout::top_down(Align::Min),
                        |ui| {
                            let (maybe_act, rect) = draw_deck_panel(
                                ui,
                                &self.audio.deck_a,
                                &mut self.deck_a_ui,
                                b_live,
                                auto_trig,
                                font_scale,
                                console_h,
                                allow_drop,
                                &mut drag_hover_target,
                            );
                            deck_a_rect = rect;
                            if let Some(act) = maybe_act {
                                self.handle_deck_action(DeckId::A, act);
                            }
                        },
                    );

                    ui.allocate_ui_with_layout(
                        Vec2::new(mixer_w, console_h),
                        Layout::top_down(Align::Min),
                        |ui| {
                            draw_mixer_panel(
                                ui,
                                &self.audio,
                                &self.automix.state,
                                eff_peak_a,
                                eff_peak_b,
                                eff_master_lufs,
                                self.config.lufs_target,
                                font_scale,
                                console_h,
                            );
                        },
                    );

                    ui.allocate_ui_with_layout(
                        Vec2::new(deck_w, console_h),
                        Layout::top_down(Align::Min),
                        |ui| {
                            let (maybe_act, rect) = draw_deck_panel(
                                ui,
                                &self.audio.deck_b,
                                &mut self.deck_b_ui,
                                a_live,
                                auto_trig,
                                font_scale,
                                console_h,
                                allow_drop,
                                &mut drag_hover_target,
                            );
                            deck_b_rect = rect;
                            if let Some(act) = maybe_act {
                                self.handle_deck_action(DeckId::B, act);
                            }
                        },
                    );
                });

                ui.add_space(6.0);

                // Lower 3-column workspace (MUDANÇAS.png): Biblioteca | Faixas | Sideview (SAMPLE | PLAYLIST | EFEITOS)
                let lower_h = ui.available_height().max(220.0);
                let side_w = if self.config.sideview_open {
                    scaled(312.0, font_scale.max(1.0)).min((total_w * 0.30).max(268.0))
                } else {
                    26.0
                };
                let gap = 6.0;
                let browser_w = (total_w - side_w - gap).max(420.0);
                let ref_bpm = self.reference_bpm_for_filter();
                let pending_bpm = self.analyzer.pending_count();
                let mut browser_actions = Vec::new();
                let mut sampler_actions = Vec::new();
                let mut minimix_actions = Vec::new();

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.allocate_ui_with_layout(
                        Vec2::new(browser_w, lower_h),
                        Layout::top_down(Align::Min),
                        |ui| {
                            browser_actions = draw_browser_panel(
                                ui,
                                &mut self.browser_ui,
                                &mut self.hd_browser,
                                &mut self.search_filter,
                                &self.tracks_cache,
                                self.total_counts,
                                &self.playlists_cache,
                                &self.playlist_entries_cache,
                                &self.config.music_folders,
                                &self.automix,
                                &mut self.config.automix,
                                ref_bpm,
                                pending_bpm,
                                font_scale,
                                allow_drop,
                                &mut drag_hover_target,
                                &mut playlist_drop_rects,
                            );
                        },
                    );

                    ui.add_space(gap);

                    ui.allocate_ui_with_layout(
                        Vec2::new(side_w, lower_h),
                        Layout::top_down(Align::Min),
                        |ui| {
                            if !self.config.sideview_open {
                                Frame::new()
                                    .fill(BG_PANEL)
                                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                    .corner_radius(10.0)
                                    .inner_margin(2.0)
                                    .show(ui, |ui| {
                                        if ui
                                            .add(
                                                Button::new(
                                                    RichText::new("◀")
                                                        .size(scaled(12.0, font_scale))
                                                        .strong()
                                                        .color(DECK_A),
                                                )
                                                .fill(BG_ELEVATED)
                                                .min_size(Vec2::new(20.0, lower_h - 6.0)),
                                            )
                                            .on_hover_text(
                                                "Abrir painel lateral (Sample / Playlist / Efeitos)",
                                            )
                                            .clicked()
                                        {
                                            self.config.sideview_open = true;
                                            let _ = self.config.save();
                                        }
                                    });
                            } else {
                                Frame::new()
                                    .fill(BG_PANEL)
                                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                    .corner_radius(10.0)
                                    .inner_margin(7.0)
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.set_min_height((lower_h - 14.0).max(180.0));

                                        // Cabeçalho do Sideview: SAMPLE | PLAYLIST | EFEITOS | ▶
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 3.0;
                                            let tab_w = ((ui.available_width() - 32.0) / 3.0)
                                                .max(58.0);
                                            for (tab, lbl, accent) in [
                                                (SideviewTab::Sample, "SAMPLE", WARN_AMBER),
                                                (SideviewTab::Playlist, "PLAYLIST", AUTOMIX_PURPLE),
                                                (SideviewTab::Effects, "EFEITOS", KEY_LOCK_GREEN),
                                            ] {
                                                let act = self.sideview_tab == tab;
                                                if ui
                                                    .add(
                                                        Button::new(
                                                            RichText::new(lbl)
                                                                .size(scaled(10.0, font_scale))
                                                                .strong()
                                                                .color(if act {
                                                                    DARK_TEXT_ON_ACCENT
                                                                } else {
                                                                    accent
                                                                }),
                                                        )
                                                        .fill(if act { accent } else { BG_ELEVATED })
                                                        .min_size(Vec2::new(
                                                            tab_w,
                                                            scaled(24.0, font_scale),
                                                        )),
                                                    )
                                                    .clicked()
                                                {
                                                    self.sideview_tab = tab;
                                                }
                                            }
                                            if ui
                                                .add(
                                                    Button::new(
                                                        RichText::new("▶")
                                                            .size(scaled(10.5, font_scale)),
                                                    )
                                                    .min_size(Vec2::new(
                                                        22.0,
                                                        scaled(24.0, font_scale),
                                                    )),
                                                )
                                                .on_hover_text("Recolher painel lateral")
                                                .clicked()
                                            {
                                                self.config.sideview_open = false;
                                                let _ = self.config.save();
                                            }
                                        });

                                        ui.add_space(5.0);
                                        let body_h = ui.available_height().max(140.0);
                                        match self.sideview_tab {
                                            SideviewTab::Sample => {
                                                sampler_actions = draw_sideview_sampler_panel(
                                                    ui,
                                                    &mut self.config.sampler,
                                                    &self.audio.sampler,
                                                    &self.config.shortcuts,
                                                    &mut self.sampler_ui,
                                                    font_scale,
                                                    allow_drop,
                                                    &mut drag_hover_target,
                                                    &mut pad_drop_rects,
                                                    body_h,
                                                );
                                            }
                                            SideviewTab::Playlist => {
                                                self.draw_sideview_playlist_panel(
                                                    ui,
                                                    font_scale,
                                                    allow_drop,
                                                    &mut drag_hover_target,
                                                    &mut playlist_drop_rects,
                                                );
                                            }
                                            SideviewTab::Effects => {
                                                minimix_actions = draw_sideview_effects_panel(
                                                    ui,
                                                    &self.audio,
                                                    &mut self.config.minimix,
                                                    &mut self.minimix_ui,
                                                    font_scale,
                                                );
                                            }
                                        }
                                    });
                            }
                        },
                    );
                });

                if !browser_actions.is_empty() {
                    self.handle_browser_actions(browser_actions);
                }
                if !sampler_actions.is_empty() {
                    self.handle_sampler_actions(sampler_actions);
                }
                if !minimix_actions.is_empty() {
                    self.handle_minimix_actions(minimix_actions);
                }
            });

        // Handle OS-level file drops onto Decks A/B, Sampler Pads, playlists, or auto-deck
        if allow_drop {
            let os_dropped: Vec<PathBuf> = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.as_ref())
                    .filter(|p| p.is_file() && is_supported_media_ext(p))
                    .cloned()
                    .collect()
            });
            if !os_dropped.is_empty() {
                let to_drag_ref = |p: &PathBuf| DragTrackRef::HdFile {
                    display_title: p
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Faixa")
                        .to_string(),
                    path: p.clone(),
                    db_track: None,
                };
                let pointer_pos = ctx.input(|i| i.pointer.latest_pos());
                if let Some(pos) = pointer_pos
                    && deck_a_rect.contains(pos)
                {
                    if let Some(track) = self.resolve_drag_track_ref(to_drag_ref(&os_dropped[0])) {
                        self.request_load_track_to_deck(DeckId::A, track);
                    }
                } else if let Some(pos) = pointer_pos
                    && deck_b_rect.contains(pos)
                {
                    if let Some(track) = self.resolve_drag_track_ref(to_drag_ref(&os_dropped[0])) {
                        self.request_load_track_to_deck(DeckId::B, track);
                    }
                } else if let Some(pos) = pointer_pos
                    && let Some((pad_idx, _)) =
                        pad_drop_rects.iter().find(|(_, rect)| rect.contains(pos))
                {
                    self.spawn_load_sample_pad(*pad_idx, os_dropped[0].clone(), true);
                } else if let Some(pos) = pointer_pos
                    && let Some((pid, _)) =
                        playlist_drop_rects.iter().find(|(_, rect)| rect.contains(pos))
                {
                    let items: Vec<DragTrackRef> = os_dropped.iter().map(to_drag_ref).collect();
                    self.add_shortcuts_to_playlist(*pid, items);
                } else if let BrowserSelection::Playlist(pid) = self.browser_ui.selection {
                    let items: Vec<DragTrackRef> = os_dropped.iter().map(to_drag_ref).collect();
                    self.add_shortcuts_to_playlist(pid, items);
                } else if let Some(track) = self.resolve_drag_track_ref(to_drag_ref(&os_dropped[0]))
                {
                    self.load_track_auto_deck(track);
                }
            }
        }

        // Floating drag preview ghost following cursor while dragging tracks
        if allow_drop
            && let Some(payload) = egui::DragAndDrop::payload::<DraggedTracksPayload>(ctx)
            && let Some(pos) = ctx.input(|i| i.pointer.latest_pos())
        {
            let count = payload.items.len();
            let line1 = if count == 1 {
                let title = payload.items[0].display_title();
                let short: String = if title.chars().count() > 42 {
                    format!("{}…", title.chars().take(42).collect::<String>())
                } else {
                    title.to_string()
                };
                format!("♪ {short}")
            } else {
                format!("♪ {count} músicas selecionadas")
            };
            let (line2, line2_col, border_col) = match &drag_hover_target {
                DragHoverTarget::Playlist {
                    name,
                    already_source: false,
                } => (
                    format!("➕ Criar atalho em \"{name}\" (não move o arquivo)"),
                    KEY_LOCK_GREEN,
                    KEY_LOCK_GREEN,
                ),
                DragHoverTarget::Playlist {
                    name,
                    already_source: true,
                } => (
                    format!("Já está em \"{name}\""),
                    TEXT_SECONDARY,
                    BORDER_SUBTLE,
                ),
                DragHoverTarget::Deck {
                    deck,
                    is_playing: false,
                } => {
                    let c = match deck {
                        DeckId::A => DECK_A,
                        DeckId::B => DECK_B,
                    };
                    (format!("▶ Carregar no {}", deck.label()), c, c)
                }
                DragHoverTarget::Deck {
                    deck,
                    is_playing: true,
                } => (
                    format!("⚠ {} tocando — solte para confirmar", deck.label()),
                    WARN_RED,
                    WARN_RED,
                ),
                DragHoverTarget::SamplePad { label, .. } => (
                    format!("🥁 Carregar sample em {label}"),
                    WARN_AMBER,
                    WARN_AMBER,
                ),
                DragHoverTarget::None => (
                    "Arraste até uma Playlist, Deck A / B ou Pad do Sampler".to_string(),
                    TEXT_MUTED,
                    BORDER_SUBTLE,
                ),
            };
            egui::Area::new(egui::Id::new("rustdj_drag_ghost"))
                .order(egui::Order::Tooltip)
                .interactable(false)
                .fixed_pos(pos + Vec2::new(14.0, 14.0))
                .show(ctx, |ui| {
                    Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(20, 20, 24, 240))
                        .stroke(Stroke::new(1.5_f32, border_col))
                        .corner_radius(8.0)
                        .inner_margin(Vec2::new(10.0, 6.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(line1)
                                    .size(scaled(12.5, font_scale))
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.label(
                                RichText::new(line2)
                                    .size(scaled(11.5, font_scale))
                                    .color(line2_col),
                            );
                        });
                });
        }

        // Confirmation modal when attempting to replace a currently playing deck
        if let Some(pending) = self.pending_deck_confirm.clone() {
            let deck_label = pending.deck.label();
            let deck_accent = match pending.deck {
                DeckId::A => DECK_A,
                DeckId::B => DECK_B,
            };
            let current_title = match pending.deck {
                DeckId::A => self.deck_a_ui.track.as_ref().map(|t| t.title.as_str()),
                DeckId::B => self.deck_b_ui.track.as_ref().map(|t| t.title.as_str()),
            }
            .unwrap_or("faixa atual");
            let mut confirm = false;
            let mut cancel = false;

            let modal_resp = egui::Modal::new(egui::Id::new("confirm_replace_playing_deck"))
                .backdrop_color(Color32::from_black_alpha(150))
                .frame(
                    Frame::new()
                        .fill(BG_PANEL)
                        .stroke(Stroke::new(1.5_f32, WARN_RED))
                        .corner_radius(10.0)
                        .inner_margin(Vec2::new(18.0, 16.0)),
                )
                .show(ctx, |ui| {
                    ui.set_width(420.0);
                    ui.horizontal(|ui| {
                        draw_pill(
                            ui,
                            "⚠ ATENÇÃO",
                            WARN_RED,
                            Color32::from_rgba_unmultiplied(235, 77, 75, 36),
                            Some(WARN_RED),
                            scaled(12.0, font_scale),
                        );
                        ui.label(
                            RichText::new(format!("{deck_label} está tocando!"))
                                .size(scaled(16.0, font_scale))
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                    });
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!(
                            "Deseja realmente carregar \"{}\" e interromper a música atual?",
                            pending.track.title
                        ))
                        .size(scaled(13.5, font_scale))
                        .color(TEXT_PRIMARY),
                    );
                    ui.add_space(6.0);
                    Frame::new()
                        .fill(BG_INPUT)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .corner_radius(6.0)
                        .inner_margin(Vec2::new(10.0, 6.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(format!("Tocando agora: {current_title}"))
                                    .size(scaled(12.0, font_scale))
                                    .color(deck_accent),
                            );
                            ui.label(
                                RichText::new(format!("Nova música: {}", pending.track.title))
                                    .size(scaled(12.0, font_scale))
                                    .color(TEXT_SECONDARY),
                            );
                        });
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(format!("Sim, carregar no {deck_label}"))
                                        .size(scaled(13.0, font_scale))
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(WARN_RED)
                                .min_size(Vec2::new(0.0, scaled(30.0, font_scale))),
                            )
                            .clicked()
                        {
                            confirm = true;
                        }
                        if ui
                            .add(
                                Button::new(
                                    RichText::new("Cancelar")
                                        .size(scaled(13.0, font_scale))
                                        .color(TEXT_PRIMARY),
                                )
                                .min_size(Vec2::new(96.0, scaled(30.0, font_scale))),
                            )
                            .clicked()
                        {
                            cancel = true;
                        }
                    });
                });

            if confirm {
                self.pending_deck_confirm = None;
                self.load_track_to_deck(pending.deck, pending.track, false);
            } else if cancel || modal_resp.should_close() {
                self.pending_deck_confirm = None;
            }
        }

        // Compact Sampler Pad Editor modal (waveform, Trim IN/OUT, auto-trim silence)
        if self.sampler_ui.editor_pad_idx.is_some() {
            let ed_actions = draw_pad_editor_modal(
                ctx,
                &mut self.config.sampler,
                &self.audio.sampler,
                &mut self.sampler_ui,
                font_scale,
            );
            self.handle_sampler_actions(ed_actions);
        }

        // Tabbed Settings Modal (Audio, Shortcuts, General, Library)
        let pending_analysis = self.analyzer.pending_count();
        let settings_out = self.audio_modal.show(
            ctx,
            &mut self.audio,
            &mut self.config,
            self.total_counts.0,
            self.audio_ram_cache.len(),
            pending_analysis,
        );
        if let Some(new_audio_cfg) = settings_out.apply_audio {
            self.config.audio = new_audio_cfg;
            let _ = self.config.save();
            self.set_banner(
                if self.audio.status.active {
                    format!(
                        "Áudio configurado: {} ({})",
                        self.audio.status.device_name, self.audio.status.host_name
                    )
                } else {
                    "Falha ao abrir dispositivo de áudio selecionado".to_string()
                },
                !self.audio.status.active,
            );
        }
        if settings_out.font_scale_changed {
            apply_studio_theme(ctx, self.config.ui_font_scale);
        }
        if settings_out.apply_pitch_range_to_decks {
            let p = self.config.default_pitch_range_pct.clamp(8.0, 50.0);
            self.deck_a_ui.pitch_range_pct = p;
            self.deck_b_ui.pitch_range_pct = p;
        }
        if settings_out.lufs_config_changed {
            self.apply_lufs_gain_to_decks();
        }
        if settings_out.config_changed {
            let _ = self.config.save();
        }
        let mut settings_browser_actions = Vec::new();
        if settings_out.add_music_folder {
            settings_browser_actions.push(BrowserAction::AddMusicFolder);
        }
        if let Some(folder) = settings_out.remove_music_folder {
            settings_browser_actions.push(BrowserAction::HdRemoveSavedFolder(folder));
        }
        if settings_out.rescan_folders {
            settings_browser_actions.push(BrowserAction::RescanFolders);
        }
        if settings_out.prune_missing_tracks {
            settings_browser_actions.push(BrowserAction::PruneMissingTracks);
        }
        if settings_out.clear_library_cache {
            settings_browser_actions.push(BrowserAction::ClearLibraryCache);
        }
        if !settings_browser_actions.is_empty() {
            self.handle_browser_actions(settings_browser_actions);
        }

        // Fast 10ms polling while a deck or HD folder is actively loading so results appear immediately;
        // 30 FPS when playing/prefetching/analyzing; 2 Hz light wake when watching folders so
        // incremental `notify` changes show up cleanly at ~0% CPU.
        let is_loading =
            self.deck_a_ui.loading || self.deck_b_ui.loading || self.hd_browser.loading_dir;
        if is_loading {
            ctx.request_repaint_after(Duration::from_millis(10));
        } else {
            let awaiting_video_dur = self.video_player.active_deck().is_some()
                && ((self.deck_a_ui.is_video_only && self.deck_a_ui.video_dur_secs <= 0.0)
                    || (self.deck_b_ui.is_video_only && self.deck_b_ui.video_dur_secs <= 0.0));
            let is_active = self.audio.deck_a.shared.playing.load(Ordering::Relaxed)
                || self.audio.deck_b.shared.playing.load(Ordering::Relaxed)
                || self.deck_a_ui.video_playing
                || self.deck_b_ui.video_playing
                || self.audio.sampler.shared.any_active()
                || self.active_main_tab == MainTab::MiniMix
                || self.audio.status.input_active
                || self.load_cancel_a.is_some()
                || self.load_cancel_b.is_some()
                || awaiting_video_dur
                || self.prefetch_in_flight.is_some()
                || self.automix.is_active()
                || self.scan_rx.is_some()
                || self.analyzer.pending_count() > 0
                || egui::DragAndDrop::has_any_payload(ctx);
            if is_active {
                ctx.request_repaint_after(Duration::from_millis(33));
            } else if !self.config.music_folders.is_empty() {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_click_prefers_empty_deck_first() {
        assert_eq!(
            choose_deck_for_double_click(false, false, false, false, None),
            Some(DeckId::A)
        );
        assert_eq!(
            choose_deck_for_double_click(true, false, false, false, Some(DeckId::A)),
            Some(DeckId::B)
        );
        assert_eq!(
            choose_deck_for_double_click(false, false, true, false, Some(DeckId::B)),
            Some(DeckId::A)
        );
        assert_eq!(
            choose_deck_for_double_click(false, false, true, true, Some(DeckId::B)),
            Some(DeckId::A)
        );
        assert_eq!(
            choose_deck_for_double_click(true, true, false, false, Some(DeckId::A)),
            Some(DeckId::B)
        );
    }

    #[test]
    fn double_click_never_picks_a_playing_deck_even_defensively() {
        assert_eq!(
            choose_deck_for_double_click(false, true, false, false, None),
            Some(DeckId::B)
        );
        assert_eq!(
            choose_deck_for_double_click(false, false, false, true, Some(DeckId::A)),
            Some(DeckId::A)
        );
        assert_eq!(
            choose_deck_for_double_click(false, true, true, false, Some(DeckId::A)),
            Some(DeckId::B)
        );
        assert_eq!(
            choose_deck_for_double_click(true, false, false, true, Some(DeckId::B)),
            Some(DeckId::A)
        );
        assert_eq!(
            choose_deck_for_double_click(false, true, false, true, None),
            None
        );
    }

    #[test]
    fn double_click_picks_non_playing_deck_or_alternates_when_both_paused() {
        assert_eq!(
            choose_deck_for_double_click(true, true, true, false, Some(DeckId::A)),
            Some(DeckId::B)
        );
        assert_eq!(
            choose_deck_for_double_click(true, false, true, true, Some(DeckId::B)),
            Some(DeckId::A)
        );
        assert_eq!(
            choose_deck_for_double_click(true, false, true, false, Some(DeckId::A)),
            Some(DeckId::B)
        );
        assert_eq!(
            choose_deck_for_double_click(true, false, true, false, Some(DeckId::B)),
            Some(DeckId::A)
        );
        assert_eq!(
            choose_deck_for_double_click(true, true, true, true, Some(DeckId::A)),
            None
        );
    }

    #[test]
    fn video_open_defers_while_other_deck_is_playing() {
        // Loading paused onto B while A is playing must NOT steal mpv
        assert!(should_defer_video_open(DeckId::B, false, true, false));
        // Loading paused onto A while B is playing must NOT steal mpv
        assert!(should_defer_video_open(DeckId::A, false, false, true));
        // Loading paused when neither or only the target deck is playing opens immediately
        assert!(!should_defer_video_open(DeckId::A, false, false, false));
        assert!(!should_defer_video_open(DeckId::B, false, false, false));
        assert!(!should_defer_video_open(DeckId::A, false, true, false));
        assert!(!should_defer_video_open(DeckId::B, false, false, true));
        // Explicit autoplay always opens mpv immediately
        assert!(!should_defer_video_open(DeckId::A, true, false, true));
        assert!(!should_defer_video_open(DeckId::B, true, true, false));
    }

    #[test]
    fn fallback_video_level_scales_with_gain_and_handles_empty() {
        assert_eq!(estimate_fallback_video_level(&[], 1.0, 10.0, 1.0), 0.0);
        assert_eq!(estimate_fallback_video_level(&[200, 200], 1.0, 0.0, 1.0), 0.0);
        assert_eq!(estimate_fallback_video_level(&[200, 200], 1.0, 10.0, 0.0), 0.0);
        assert_eq!(estimate_fallback_video_level(&[200, 200], f64::NAN, 10.0, 1.0), 0.0);

        let peaks = [0u8, 0, 255, 255, 255, 0, 0];
        let mid_full = estimate_fallback_video_level(&peaks, 5.0, 10.0, 1.0);
        assert!((mid_full - 1.0).abs() < 1e-4, "got {mid_full}");

        let mid_half = estimate_fallback_video_level(&peaks, 5.0, 10.0, 0.5);
        assert!((mid_half - 0.5).abs() < 1e-4, "got {mid_half}");

        let start_quiet = estimate_fallback_video_level(&peaks, 0.0, 10.0, 1.0);
        assert_eq!(start_quiet, 0.0);
    }

    #[test]
    fn test_dual_video_screen_selection_policy() {
        // When active video deck pauses while the other video deck plays, switch to the playing deck
        assert_eq!(
            choose_active_video_deck_for_dual_play(Some(DeckId::A), false, true, 0.0),
            Some(DeckId::B)
        );
        assert_eq!(
            choose_active_video_deck_for_dual_play(Some(DeckId::B), true, false, 0.0),
            Some(DeckId::A)
        );
        // When both play and crossfader is near center, keep current deck on screen
        assert_eq!(
            choose_active_video_deck_for_dual_play(Some(DeckId::A), true, true, 0.0),
            None
        );
        assert_eq!(
            choose_active_video_deck_for_dual_play(Some(DeckId::B), true, true, 0.4),
            None
        );
        // When both play and crossfader is slammed fully to one side, follow that side
        assert_eq!(
            choose_active_video_deck_for_dual_play(Some(DeckId::B), true, true, -0.9),
            Some(DeckId::A)
        );
        assert_eq!(
            choose_active_video_deck_for_dual_play(Some(DeckId::A), true, true, 0.9),
            Some(DeckId::B)
        );
        // Neither playing -> no switch
        assert_eq!(
            choose_active_video_deck_for_dual_play(Some(DeckId::A), false, false, 0.0),
            None
        );
    }
}

