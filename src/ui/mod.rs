pub mod audio_settings;
pub mod browser_view;
pub mod deck_view;
pub mod mixer_view;
pub mod theme;

use crate::analysis::{AnalysisResult, AnalysisWorker};
use crate::audio::deck::DeckId;
use crate::audio::decode::{TrackAudio, decode_audio_file_fast};
use crate::audio::dsp::{equal_power_crossfade, lufs_gain_multiplier};
use crate::audio::{AudioEngine, VH_PAD_COUNT};
use crate::automix::{AutomixAction, AutomixController, DeckSnapshot};
use crate::config::{AppConfig, db_path_for, default_vh_pads};
use crate::library::db::{LibraryDb, PlaylistEntry, PlaylistRecord, SearchFilter, TrackRecord};
use crate::library::fs_browser::HdBrowserState;
use crate::library::{
    ScanProgress, display_path_string, index_single_file, is_supported_video_ext, scan_folders_bg,
};
use crate::ui::audio_settings::AudioSettingsModal;
use crate::ui::browser_view::{BrowserAction, BrowserSelection, BrowserUiState, draw_browser_panel};
use crate::ui::deck_view::{DeckUiAction, DeckUiState, draw_deck_panel};
use crate::ui::mixer_view::draw_mixer_panel;
use crate::ui::theme::{
    AUTOMIX_PURPLE, BG_ELEVATED, BG_INPUT, BG_MAIN, BG_PANEL, BORDER_SUBTLE, DARK_TEXT_ON_ACCENT,
    DECK_A, DECK_B, KEY_LOCK_GREEN, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WARN_AMBER, WARN_RED,
    apply_studio_theme, draw_pill, draw_vu_meter_horizontal, format_time, scaled,
};
use crate::video::{FloatingVideoPlayer, VideoPreviewPlayer};
use crossbeam_channel::{Receiver, Sender, unbounded};
use egui::{Align, Button, Color32, Frame, Layout, RichText, Slider, Stroke, Vec2};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

struct LoadedTrackMsg {
    deck: DeckId,
    track: TrackRecord,
    audio: Result<Arc<TrackAudio>, String>,
}

struct LoadedPreviewMsg {
    title: String,
    audio: Result<Arc<TrackAudio>, String>,
}

struct LoadedVhMsg {
    index: usize,
    label: String,
    audio: Result<Arc<TrackAudio>, String>,
}

/// Pure decision function for smart double-click loading:
/// 1. Prefers an empty deck (A then B)
/// 2. Otherwise prefers a deck that is NOT currently playing (alternating if both paused)
/// 3. Never interrupts when both decks are actively playing (`None`)
pub fn choose_deck_for_double_click(
    a_has_track: bool,
    a_playing: bool,
    b_has_track: bool,
    b_playing: bool,
    last_loaded: Option<DeckId>,
) -> Option<DeckId> {
    if !a_has_track {
        return Some(DeckId::A);
    }
    if !b_has_track {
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

pub struct RustDjApp {
    config: AppConfig,
    db: LibraryDb,
    audio: AudioEngine,
    analyzer: AnalysisWorker,
    automix: AutomixController,
    video_player: FloatingVideoPlayer,
    video_preview: VideoPreviewPlayer,

    deck_a_ui: DeckUiState,
    deck_b_ui: DeckUiState,
    deck_a_is_video: bool,
    deck_b_is_video: bool,
    pending_autoplay_a: bool,
    pending_autoplay_b: bool,
    last_loaded_deck: Option<DeckId>,
    audio_ram_cache: Vec<(String, Arc<TrackAudio>)>,

    // Independent Headphone Audio Preview state
    preview_title: Option<String>,
    preview_loading: bool,
    preview_tx: Sender<LoadedPreviewMsg>,
    preview_rx: Receiver<LoadedPreviewMsg>,

    // VH / Carimbo 8-Pad Sampler state
    vh_loaded: [bool; VH_PAD_COUNT],
    vh_tx: Sender<LoadedVhMsg>,
    vh_rx: Receiver<LoadedVhMsg>,

    browser_ui: BrowserUiState,
    hd_browser: HdBrowserState,
    search_filter: SearchFilter,
    tracks_cache: Vec<TrackRecord>,
    total_counts: (usize, usize),
    playlists_cache: Vec<PlaylistRecord>,
    playlist_entries_cache: Vec<PlaylistEntry>,
    automix_entries_cache: Vec<PlaylistEntry>,

    audio_modal: AudioSettingsModal,
    scan_rx: Option<Receiver<ScanProgress>>,
    load_tx: Sender<LoadedTrackMsg>,
    load_rx: Receiver<LoadedTrackMsg>,

    status_banner: Option<(String, bool, Instant)>,
    last_frame_at: Instant,
}

impl RustDjApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut config = AppConfig::load();
        if config.vh_pads.len() < VH_PAD_COUNT {
            let defaults = default_vh_pads();
            for i in config.vh_pads.len()..VH_PAD_COUNT {
                config.vh_pads.push(defaults[i].clone());
            }
        }
        apply_studio_theme(&cc.egui_ctx, config.ui_font_scale);

        let database_path = db_path_for(&config);
        let db = LibraryDb::open(&database_path).expect("Falha ao abrir banco SQLite da biblioteca");
        let _ = db.clear_previous_days_session_played();
        let audio = AudioEngine::start(&config.audio);
        audio.mixer.set_vh_vol(config.vh_volume);
        audio
            .mixer
            .vh_auto_duck
            .store(config.vh_auto_duck, Ordering::Release);
        let analyzer = AnalysisWorker::start(database_path.clone());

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
        let hd_browser = HdBrowserState::new(initial_hd_dir, &db);

        let (load_tx, load_rx) = unbounded();
        let (preview_tx, preview_rx) = unbounded();
        let (vh_tx, vh_rx) = unbounded();
        let audio_modal = AudioSettingsModal::new(&config.audio);

        let mut app = Self {
            config,
            db,
            audio,
            analyzer,
            automix: AutomixController::new(),
            video_player: FloatingVideoPlayer::new(),
            video_preview: VideoPreviewPlayer::new(),
            deck_a_ui: DeckUiState::default(),
            deck_b_ui: DeckUiState::default(),
            deck_a_is_video: false,
            deck_b_is_video: false,
            pending_autoplay_a: false,
            pending_autoplay_b: false,
            last_loaded_deck: None,
            audio_ram_cache: Vec::new(),
            preview_title: None,
            preview_loading: false,
            preview_tx,
            preview_rx,
            vh_loaded: [false; VH_PAD_COUNT],
            vh_tx,
            vh_rx,
            browser_ui: BrowserUiState::default(),
            hd_browser,
            search_filter: SearchFilter::default(),
            tracks_cache: Vec::new(),
            total_counts: (0, 0),
            playlists_cache: Vec::new(),
            playlist_entries_cache: Vec::new(),
            automix_entries_cache: Vec::new(),
            audio_modal,
            scan_rx: None,
            load_tx,
            load_rx,
            status_banner: None,
            last_frame_at: Instant::now(),
        };

        // Preload any configured VH / Carimbo pads in the background for 0ms latency live triggering
        for idx in 0..VH_PAD_COUNT {
            if let Some(path_str) = app.config.vh_pads[idx].path.clone() {
                let label = app.config.vh_pads[idx].label.clone();
                app.spawn_load_vh_pad(idx, label, PathBuf::from(path_str));
            }
        }

        if app.audio.status.fallback_used {
            let dev = app.audio.status.device_name.clone();
            app.set_banner(
                format!("Placa externa indisponível — usando placa interna: {dev}"),
                false,
            );
        }

        app.refresh_all_views();
        app.enqueue_pending_analysis(120);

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
        scan_folders_bg(db_path_for(&self.config), folders, tx);
    }

    fn load_track_auto_deck(&mut self, track: TrackRecord) {
        let a_has = self.audio.deck_a.shared.has_track.load(Ordering::Acquire)
            || self.deck_a_ui.is_video_only
            || self.deck_a_ui.loading;
        let a_playing = self.audio.deck_a.shared.playing.load(Ordering::Acquire)
            || self.deck_a_ui.video_playing;
        let b_has = self.audio.deck_b.shared.has_track.load(Ordering::Acquire)
            || self.deck_b_ui.is_video_only
            || self.deck_b_ui.loading;
        let b_playing = self.audio.deck_b.shared.playing.load(Ordering::Acquire)
            || self.deck_b_ui.video_playing;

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
                "Os dois decks estão tocando — pause um deck ou clique em A / B.",
                false,
            );
        }
    }

    fn cache_audio_in_ram(&mut self, path: &str, audio: Arc<TrackAudio>) {
        if let Some(pos) = self.audio_ram_cache.iter().position(|(p, _)| p == path) {
            self.audio_ram_cache.remove(pos);
        }
        self.audio_ram_cache.push((path.to_string(), audio));
        const MAX_RAM_CACHED_TRACKS: usize = 4;
        if self.audio_ram_cache.len() > MAX_RAM_CACHED_TRACKS {
            self.audio_ram_cache.remove(0);
        }
    }

    fn finish_deck_load(
        &mut self,
        deck: DeckId,
        track: TrackRecord,
        audio: Arc<TrackAudio>,
        autoplay: bool,
    ) {
        let out_sr = self.audio.status.sample_rate;
        let is_video = is_supported_video_ext(Path::new(&track.path));
        let ui_state = match deck {
            DeckId::A => &mut self.deck_a_ui,
            DeckId::B => &mut self.deck_b_ui,
        };
        ui_state.loading = false;
        ui_state.waveform_peaks = audio.waveform_peaks.clone();

        if track.waveform_peaks.is_empty() {
            let _ = self.db.update_track_analysis(
                track.id,
                None,
                &audio.waveform_peaks,
                Some(audio.duration_secs),
            );
        }
        if track.lufs_integrated.is_none() || track.bpm.is_none() {
            self.analyzer
                .enqueue_with_audio(track.id, track.path.clone(), Arc::clone(&audio));
        }

        let deck_handle = self.audio.deck(deck);
        deck_handle.shared.cancel_fade_out();
        deck_handle.load_track(audio, out_sr);

        // Auto-apply saved Pitch / Formant for this playback (or reset cleanly to 0.0 st)
        let saved_pitch = track.saved_pitch_semitones.unwrap_or(0.0);
        let saved_auto = track.saved_formant_auto;
        let saved_formant = track
            .saved_formant_semitones
            .unwrap_or(if saved_auto { -saved_pitch } else { 0.0 });
        deck_handle.set_pitch_formant(saved_pitch, saved_formant, saved_auto);

        // Apply optional LUFS Auto-Gain normalization
        let lufs_mult = if self.config.auto_lufs_normalize {
            lufs_gain_multiplier(track.lufs_integrated, self.config.lufs_target)
        } else {
            1.0
        };
        deck_handle.shared.set_lufs_gain(lufs_mult);

        if autoplay {
            deck_handle.play();
        }

        if let Some(sp) = track.saved_pitch_semitones
            && sp.abs() >= 0.05
        {
            self.set_banner(
                format!(
                    "{}: '{}' carregada no tom salvo ({:+.1} st)",
                    deck.label(),
                    track.title,
                    sp
                ),
                false,
            );
        }

        if is_video {
            if let Err(err) = self.video_player.open_for_deck(
                deck,
                Path::new(&track.path),
                true,
                !autoplay,
            ) {
                self.set_banner(err, true);
            }
        } else if self.video_player.active_deck() == Some(deck) {
            self.video_player.close();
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

    fn start_preview_path(&mut self, path: PathBuf, title: String) {
        if is_supported_video_ext(&path) {
            // Independent Video Preview window (never touches on-air FloatingVideoPlayer!)
            match self.video_preview.preview_file(&path, false) {
                Ok(()) => {
                    self.set_banner(format!("Preview de Vídeo: {title}"), false);
                }
                Err(err) => self.set_banner(err, true),
            }
            return;
        }

        // Audio Preview in independent Headphone / Preview player
        self.preview_title = Some(title.clone());
        let path_str = path.to_string_lossy().to_string();
        if let Some((_, cached)) = self.audio_ram_cache.iter().find(|(p, _)| p == &path_str) {
            self.preview_loading = false;
            self.audio.load_preview(Arc::clone(cached), true);
            return;
        }

        self.preview_loading = true;
        let tx = self.preview_tx.clone();
        std::thread::Builder::new()
            .name("stageplay-preview-load".to_string())
            .spawn(move || {
                let res = decode_audio_file_fast(&path, None)
                    .map(Arc::new)
                    .map_err(|e| e.to_string());
                let _ = tx.send(LoadedPreviewMsg { title, audio: res });
            })
            .ok();
    }

    fn spawn_load_vh_pad(&mut self, index: usize, label: String, path: PathBuf) {
        if index >= VH_PAD_COUNT {
            return;
        }
        let tx = self.vh_tx.clone();
        std::thread::Builder::new()
            .name(format!("stageplay-vh-load-{index}"))
            .spawn(move || {
                let res = decode_audio_file_fast(&path, None)
                    .map(Arc::new)
                    .map_err(|e| e.to_string());
                let _ = tx.send(LoadedVhMsg {
                    index,
                    label,
                    audio: res,
                });
            })
            .ok();
    }

    fn assign_vh_pad_dialog(&mut self, index: usize) {
        if index >= VH_PAD_COUNT {
            return;
        }
        if let Some(file) = rfd::FileDialog::new()
            .set_title(format!("Escolher áudio de VH / Carimbo (Pad F{})", index + 1))
            .add_filter(
                "Áudio (MP3, WAV, FLAC, OGG, M4A)",
                &["mp3", "wav", "flac", "ogg", "m4a", "aac", "opus"],
            )
            .pick_file()
        {
            let label = file
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("VH")
                .chars()
                .take(18)
                .collect::<String>();
            let path_str = display_path_string(&file);
            self.config.vh_pads[index].label = label.clone();
            self.config.vh_pads[index].path = Some(path_str);
            let _ = self.config.save();
            self.spawn_load_vh_pad(index, label.clone(), file);
            self.set_banner(format!("Carregando VH F{}: {label}...", index + 1), false);
        }
    }

    fn clear_vh_pad(&mut self, index: usize) {
        if index >= VH_PAD_COUNT {
            return;
        }
        self.audio.clear_vh_pad(index);
        self.vh_loaded[index] = false;
        self.config.vh_pads[index].label = format!("VH {}", index + 1);
        self.config.vh_pads[index].path = None;
        let _ = self.config.save();
    }

    fn load_track_to_deck(&mut self, deck: DeckId, track: TrackRecord, autoplay: bool) {
        self.last_loaded_deck = Some(deck);
        let is_video = is_supported_video_ext(Path::new(&track.path));

        let ui_state = match deck {
            DeckId::A => {
                self.pending_autoplay_a = autoplay;
                self.deck_a_is_video = is_video;
                &mut self.deck_a_ui
            }
            DeckId::B => {
                self.pending_autoplay_b = autoplay;
                self.deck_b_is_video = is_video;
                &mut self.deck_b_ui
            }
        };
        ui_state.track = Some(track.clone());
        ui_state.waveform_peaks = track.waveform_peaks.clone();
        ui_state.on_air_secs = 0.0;
        ui_state.marked_played_this_load = false;

        // Instant video path (< 0.3s): open directly in GPU-accelerated mpv without demuxing
        // hundreds of MB of video frames in Symphonia on CPU.
        if is_video {
            self.audio.deck(deck).pause();
            ui_state.loading = false;
            ui_state.is_video_only = true;
            ui_state.video_playing = autoplay;
            match deck {
                DeckId::A => self.pending_autoplay_a = false,
                DeckId::B => self.pending_autoplay_b = false,
            }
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
            return;
        }

        ui_state.is_video_only = false;
        ui_state.video_playing = false;
        ui_state.loading = true;

        // Instant 0ms load if this track is already in the small RAM LRU cache
        if let Some(pos) = self.audio_ram_cache.iter().position(|(p, _)| p == &track.path) {
            let (_, cached_audio) = self.audio_ram_cache.remove(pos);
            self.audio_ram_cache
                .push((track.path.clone(), Arc::clone(&cached_audio)));
            match deck {
                DeckId::A => self.pending_autoplay_a = false,
                DeckId::B => self.pending_autoplay_b = false,
            }
            self.finish_deck_load(deck, track, cached_audio, autoplay);
            return;
        }

        // Pause background BPM analysis immediately so 100% of CPU & disk goes to loading this deck
        self.analyzer.set_paused(true);

        let cached_peaks = if track.waveform_peaks.is_empty() {
            None
        } else {
            Some(track.waveform_peaks.clone())
        };
        let tx = self.load_tx.clone();
        std::thread::Builder::new()
            .name(format!("rustdj-load-{}", deck.label()))
            .spawn(move || {
                let res = decode_audio_file_fast(Path::new(&track.path), cached_peaks.as_deref())
                    .map(Arc::new)
                    .map_err(|e| e.to_string());
                let _ = tx.send(LoadedTrackMsg {
                    deck,
                    track,
                    audio: res,
                });
            })
            .ok();
    }

    fn poll_background_events(&mut self) {
        // Track load completions
        while let Ok(msg) = self.load_rx.try_recv() {
            let autoplay = match msg.deck {
                DeckId::A => {
                    let ap = self.pending_autoplay_a;
                    self.pending_autoplay_a = false;
                    ap
                }
                DeckId::B => {
                    let ap = self.pending_autoplay_b;
                    self.pending_autoplay_b = false;
                    ap
                }
            };

            match msg.audio {
                Ok(audio) => {
                    self.cache_audio_in_ram(&msg.track.path, Arc::clone(&audio));
                    self.finish_deck_load(msg.deck, msg.track, audio, autoplay);
                }
                Err(err) => {
                    let ui_state = match msg.deck {
                        DeckId::A => &mut self.deck_a_ui,
                        DeckId::B => &mut self.deck_b_ui,
                    };
                    ui_state.loading = false;

                    if is_supported_video_ext(Path::new(&msg.track.path)) {
                        // Video container codec unsupported by Symphonia: open floating mpv with its own audio
                        match self.video_player.open_for_deck(
                            msg.deck,
                            Path::new(&msg.track.path),
                            false,
                            false,
                        ) {
                            Ok(()) => {
                                self.set_banner(
                                    format!(
                                        "Vídeo '{}' aberto na janela flutuante (mpv)",
                                        msg.track.title
                                    ),
                                    false,
                                );
                            }
                            Err(verr) => {
                                self.set_banner(verr, true);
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
            self.enqueue_pending_analysis(200);
        }

        // Audio Preview load completions
        while let Ok(msg) = self.preview_rx.try_recv() {
            self.preview_loading = false;
            match msg.audio {
                Ok(audio) => {
                    self.preview_title = Some(msg.title);
                    self.audio.load_preview(audio, true);
                }
                Err(err) => {
                    self.set_banner(format!("Erro no Preview '{}': {err}", msg.title), true);
                }
            }
        }

        // VH / Carimbo pad load completions
        while let Ok(msg) = self.vh_rx.try_recv() {
            if msg.index < VH_PAD_COUNT {
                match msg.audio {
                    Ok(audio) => {
                        let gain = self.config.vh_pads[msg.index].gain;
                        self.audio.load_vh_pad(msg.index, audio, gain);
                        self.vh_loaded[msg.index] = true;
                        self.set_banner(
                            format!("VH F{} '{}' pronto para disparo!", msg.index + 1, msg.label),
                            false,
                        );
                    }
                    Err(err) => {
                        self.vh_loaded[msg.index] = false;
                        self.set_banner(
                            format!("Erro ao carregar VH F{}: {err}", msg.index + 1),
                            true,
                        );
                    }
                }
            }
        }

        // Analysis results (BPM + Waveform + Integrated LUFS)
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
                    if ui.waveform_peaks.is_empty() {
                        ui.waveform_peaks = peaks.clone();
                    }
                    if t.duration_secs <= 0.0 {
                        t.duration_secs = duration_secs;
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

        let checks = [
            (
                DeckId::A,
                self.audio.deck_a.shared.playing.load(Ordering::Acquire),
                self.audio.deck_a.shared.volume() * ga * master,
                self.audio.deck_a.shared.duration_secs(),
            ),
            (
                DeckId::B,
                self.audio.deck_b.shared.playing.load(Ordering::Acquire),
                self.audio.deck_b.shared.volume() * gb * master,
                self.audio.deck_b.shared.duration_secs(),
            ),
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
            DeckUiAction::SaveTrackKey {
                track_id,
                pitch_st,
                formant_st,
                formant_auto,
            } => {
                if self
                    .db
                    .save_track_key(track_id, pitch_st, formant_st, formant_auto)
                    .is_ok()
                {
                    self.refresh_all_views();
                    self.set_banner(
                        format!("Tom salvo ({pitch_st:+.1} st) — será aplicado automaticamente!"),
                        false,
                    );
                }
            }
            DeckUiAction::SetTrackQuality { track_id, rating } => {
                if self.db.set_track_quality(track_id, rating).is_ok() {
                    self.refresh_all_views();
                    let label = TrackRecord::quality_label(rating);
                    self.set_banner(
                        if rating == 0 {
                            "Qualificação removida.".to_string()
                        } else {
                            format!("Qualidade salva: {rating}★ ({label})")
                        },
                        false,
                    );
                }
            }
            DeckUiAction::SetTrackStageNote { track_id, note } => {
                if self.db.set_track_stage_note(track_id, &note).is_ok() {
                    self.refresh_all_views();
                    self.set_banner("Nota de palco salva!", false);
                }
            }
            DeckUiAction::Seeked(secs) => {
                self.video_player.seek_deck(deck, secs);
            }
            DeckUiAction::VideoTogglePlay => {
                let (playing, track_path) = match deck {
                    DeckId::A => (
                        self.deck_a_ui.video_playing,
                        self.deck_a_ui.track.as_ref().map(|t| t.path.clone()),
                    ),
                    DeckId::B => (
                        self.deck_b_ui.video_playing,
                        self.deck_b_ui.track.as_ref().map(|t| t.path.clone()),
                    ),
                };
                if !self.video_player.is_open()
                    && let Some(path_str) = track_path
                {
                    if let Err(err) = self.video_player.open_for_deck(
                        deck,
                        Path::new(&path_str),
                        false,
                        !playing,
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
                BrowserAction::SelectLibrary | BrowserAction::SearchChanged => {
                    self.refresh_tracks();
                }
                BrowserAction::SelectHardDrive => {
                    self.hd_browser.sync_db_tracks(&self.db);
                }
                BrowserAction::SelectPlaylist => {
                    self.refresh_playlists();
                }
                BrowserAction::HdNavigate(path) => {
                    self.hd_browser.navigate_to(path, &self.db, true);
                    self.save_last_hd_folder();
                }
                BrowserAction::HdGoUp => {
                    self.hd_browser.go_up(&self.db);
                    self.save_last_hd_folder();
                }
                BrowserAction::HdGoBack => {
                    self.hd_browser.go_back(&self.db);
                    self.save_last_hd_folder();
                }
                BrowserAction::HdRefresh => {
                    self.hd_browser.refresh(&self.db);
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
                    self.set_banner("Pasta removida dos atalhos salvos.", false);
                }
                BrowserAction::HdLoadFile { deck, path } => {
                    match index_single_file(&self.db, &path) {
                        Ok(track) => {
                            self.refresh_all_views();
                            self.load_track_to_deck(deck, track, false);
                        }
                        Err(e) => self.set_banner(format!("Erro ao abrir faixa: {e}"), true),
                    }
                }
                BrowserAction::HdLoadFileAuto { path } => {
                    match index_single_file(&self.db, &path) {
                        Ok(track) => {
                            self.refresh_all_views();
                            self.load_track_auto_deck(track);
                        }
                        Err(e) => self.set_banner(format!("Erro ao abrir faixa: {e}"), true),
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
                    self.load_track_to_deck(deck, *track, false);
                }
                BrowserAction::LoadTrackAuto { track } => {
                    self.load_track_auto_deck(*track);
                }
                BrowserAction::PreviewTrack { track } => {
                    let path = PathBuf::from(&track.path);
                    self.start_preview_path(path, track.title.clone());
                }
                BrowserAction::HdPreviewFile { path } => {
                    let title = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Preview")
                        .to_string();
                    self.start_preview_path(path, title);
                }
                BrowserAction::SetTrackQuality { track_id, rating } => {
                    if self.db.set_track_quality(track_id, rating).is_ok() {
                        self.refresh_all_views();
                    }
                }
                BrowserAction::AddToPlaylist {
                    playlist_id,
                    track_id,
                } => {
                    if self.db.add_to_playlist(playlist_id, track_id).is_ok() {
                        self.refresh_playlists();
                    }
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

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let ctrl_f = ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F));
        if ctrl_f {
            self.browser_ui.selection = BrowserSelection::Library;
            self.browser_ui.focus_search_requested = true;
            return;
        }
        if ctx.wants_keyboard_input() {
            return;
        }

        let mut fired_vh: Option<usize> = None;
        ctx.input(|i| {
            // Space: Play / Pause active deck (prefers playing deck, else last loaded / A / B)
            if i.key_pressed(egui::Key::Space) {
                let a_play = self.audio.deck_a.shared.playing.load(Ordering::Acquire);
                let b_play = self.audio.deck_b.shared.playing.load(Ordering::Acquire);
                let a_has = self.audio.deck_a.shared.has_track.load(Ordering::Acquire);
                let b_has = self.audio.deck_b.shared.has_track.load(Ordering::Acquire);
                if a_play {
                    self.audio.deck_a.shared.cancel_fade_out();
                    self.audio.deck_a.toggle_play();
                } else if b_play {
                    self.audio.deck_b.shared.cancel_fade_out();
                    self.audio.deck_b.toggle_play();
                } else if self.last_loaded_deck == Some(DeckId::B) && b_has {
                    self.audio.deck_b.shared.cancel_fade_out();
                    self.audio.deck_b.toggle_play();
                } else if a_has {
                    self.audio.deck_a.shared.cancel_fade_out();
                    self.audio.deck_a.toggle_play();
                } else if b_has {
                    self.audio.deck_b.shared.cancel_fade_out();
                    self.audio.deck_b.toggle_play();
                }
            }

            // Esc: Emergency smooth Fade-Out (3s) on any playing deck
            if i.key_pressed(egui::Key::Escape) {
                self.audio.deck_a.shared.trigger_fade_out();
                self.audio.deck_b.shared.trigger_fade_out();
            }

            if i.key_pressed(egui::Key::Q) {
                self.audio.deck_a.shared.cancel_fade_out();
                self.audio.deck_a.toggle_play();
            }
            if i.key_pressed(egui::Key::W) {
                self.audio.deck_a.shared.cancel_fade_out();
                self.audio.deck_a.jump_to_cue_and_pause();
            }
            if i.key_pressed(egui::Key::P) {
                self.audio.deck_b.shared.cancel_fade_out();
                self.audio.deck_b.toggle_play();
            }
            if i.key_pressed(egui::Key::O) {
                self.audio.deck_b.shared.cancel_fade_out();
                self.audio.deck_b.jump_to_cue_and_pause();
            }

            // F1..F8: Instant VH / Carimbo triggers
            let f_keys = [
                egui::Key::F1,
                egui::Key::F2,
                egui::Key::F3,
                egui::Key::F4,
                egui::Key::F5,
                egui::Key::F6,
                egui::Key::F7,
                egui::Key::F8,
            ];
            for (idx, k) in f_keys.into_iter().enumerate() {
                if i.key_pressed(k) {
                    fired_vh = Some(idx);
                }
            }
        });

        if let Some(idx) = fired_vh {
            if !self.audio.trigger_vh_pad(idx) {
                self.set_banner(
                    format!("Pad VH F{} vazio — clique nele para escolher o áudio.", idx + 1),
                    false,
                );
            }
        }
    }

    fn reference_bpm_for_filter(&self) -> Option<f64> {
        let a_playing = self.audio.deck_a.shared.playing.load(Ordering::Relaxed);
        let b_playing = self.audio.deck_b.shared.playing.load(Ordering::Relaxed);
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
        self.analyzer
            .set_paused(self.deck_a_ui.loading || self.deck_b_ui.loading);
        if let Some(msg) = self.audio.poll_recovery(&self.config.audio) {
            self.set_banner(msg, !self.audio.status.active);
        }
        if let Some(vdeck) = self.video_player.active_deck() {
            let ui = match vdeck {
                DeckId::A => &self.deck_a_ui,
                DeckId::B => &self.deck_b_ui,
            };
            let shared = &self.audio.deck(vdeck).shared;
            let playing = if ui.is_video_only {
                ui.video_playing
            } else {
                shared.playing.load(Ordering::Acquire)
            };
            let pos = shared.position_secs();
            let tempo = shared.tempo_ratio();
            self.video_player.sync_deck(vdeck, playing, pos, tempo);
        }
        self.update_on_air_played_tracking(dt_secs);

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

        // Top bar
        egui::TopBottomPanel::top("top_header")
            .frame(
                Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .inner_margin(Vec2::new(10.0, 6.0)),
            )
            .show(ctx, |ui| {
                let top_btn_h = scaled(26.0, font_scale);
                let mut master_vol = self.audio.mixer.master_vol();
                let mut cue_vol = self.audio.mixer.cue_vol();
                let (m_peak_l, m_peak_r) = self.audio.mixer.master_peaks();

                ui.horizontal_centered(|ui| {
                    draw_pill(
                        ui,
                        "LIVE",
                        DARK_TEXT_ON_ACCENT,
                        DECK_A,
                        None,
                        scaled(11.5, font_scale),
                    );
                    ui.label(
                        RichText::new("StagePlay")
                            .size(scaled(17.0, font_scale))
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.label(
                        RichText::new("Console Pro")
                            .size(scaled(11.5, font_scale))
                            .color(DECK_A),
                    );

                    // Auto-LUFS Normalize toggle (-14 LUFS)
                    let auto_lufs = self.config.auto_lufs_normalize;
                    if ui
                        .add(
                            Button::new(
                                RichText::new(format!("Auto {:.0} LUFS", self.config.lufs_target))
                                    .size(scaled(11.0, font_scale))
                                    .strong()
                                    .color(if auto_lufs { DARK_TEXT_ON_ACCENT } else { TEXT_MUTED }),
                            )
                            .fill(if auto_lufs { KEY_LOCK_GREEN } else { BG_ELEVATED })
                            .min_size(Vec2::new(0.0, top_btn_h)),
                        )
                        .on_hover_text("Normalizar automaticamente o volume dos playbacks para o alvo LUFS")
                        .clicked()
                    {
                        self.config.auto_lufs_normalize = !auto_lufs;
                        let _ = self.config.save();
                        self.apply_lufs_gain_to_decks();
                    }

                    // Master & Headphone Cue controls moved to top bar
                    Frame::new()
                        .fill(BG_INPUT)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .corner_radius(7.0)
                        .inner_margin(Vec2::new(8.0, 3.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("MASTER")
                                        .size(scaled(12.0, font_scale))
                                        .strong()
                                        .color(TEXT_PRIMARY),
                                );
                                ui.spacing_mut().slider_width = 78.0;
                                let m_resp = ui.add(
                                    Slider::new(&mut master_vol, 0.0..=1.25)
                                        .show_value(false)
                                        .step_by(0.01),
                                );
                                if m_resp.double_clicked() {
                                    master_vol = 1.0;
                                    self.audio.mixer.set_master_vol(1.0);
                                } else if m_resp.changed() {
                                    self.audio.mixer.set_master_vol(master_vol);
                                }
                                ui.label(
                                    RichText::new(format!(
                                        "{:>3}%",
                                        (master_vol * 100.0).round() as i32
                                    ))
                                    .size(scaled(12.0, font_scale))
                                    .monospace()
                                    .color(TEXT_MUTED),
                                );
                                draw_vu_meter_horizontal(
                                    ui,
                                    m_peak_l,
                                    m_peak_r,
                                    48.0,
                                    scaled(16.0, font_scale),
                                );

                                ui.separator();

                                ui.label(
                                    RichText::new("🎧 FONE")
                                        .size(scaled(12.0, font_scale))
                                        .strong()
                                        .color(TEXT_MUTED),
                                );
                                ui.spacing_mut().slider_width = 68.0;
                                let c_resp = ui.add(
                                    Slider::new(&mut cue_vol, 0.0..=1.25)
                                        .show_value(false)
                                        .step_by(0.01),
                                );
                                if c_resp.double_clicked() {
                                    cue_vol = 1.0;
                                    self.audio.mixer.set_cue_vol(1.0);
                                } else if c_resp.changed() {
                                    self.audio.mixer.set_cue_vol(cue_vol);
                                }
                                ui.label(
                                    RichText::new(format!(
                                        "{:>3}%",
                                        (cue_vol * 100.0).round() as i32
                                    ))
                                    .size(scaled(12.0, font_scale))
                                    .monospace()
                                    .color(TEXT_MUTED),
                                );
                            });
                        });

                    if self.automix.is_active() {
                        draw_pill(
                            ui,
                            &format!("AUTO: {}", self.automix.status_text()),
                            AUTOMIX_PURPLE,
                            Color32::from_rgba_unmultiplied(185, 104, 255, 38),
                            Some(AUTOMIX_PURPLE),
                            scaled(12.0, font_scale),
                        );
                    }

                    if let Some((msg, is_err, _)) = &self.status_banner {
                        let col = if *is_err { WARN_RED } else { KEY_LOCK_GREEN };
                        ui.add(
                            egui::Label::new(
                                RichText::new(msg)
                                    .size(scaled(12.5, font_scale))
                                    .strong()
                                    .color(col),
                            )
                            .truncate(),
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                Button::new(
                                    RichText::new("⚙ Áudio")
                                        .size(scaled(12.5, font_scale))
                                        .strong(),
                                )
                                .min_size(Vec2::new(0.0, top_btn_h)),
                            )
                            .on_hover_text("Configurações de Áudio & Driver ASIO")
                            .clicked()
                        {
                            self.audio_modal.open_with(&self.config.audio);
                        }

                        // Audio driver status pill (truncated cleanly)
                        let st = &self.audio.status;
                        let (pill_col, pill_txt) = if st.active {
                            let short_dev: String = if st.device_name.chars().count() > 16 {
                                format!("{}…", st.device_name.chars().take(16).collect::<String>())
                            } else {
                                st.device_name.clone()
                            };
                            if st.is_asio {
                                (
                                    KEY_LOCK_GREEN,
                                    format!(
                                        "ASIO: {short_dev} ({}Hz • {:.1}ms)",
                                        st.sample_rate, st.latency_ms
                                    ),
                                )
                            } else {
                                (
                                    DECK_A,
                                    format!(
                                        "{}: {short_dev} ({}Hz • {:.1}ms)",
                                        st.host_name, st.sample_rate, st.latency_ms
                                    ),
                                )
                            }
                        } else {
                            (WARN_RED, "Áudio Offline".to_string())
                        };
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(pill_txt)
                                        .size(scaled(12.0, font_scale))
                                        .color(pill_col),
                                )
                                .fill(BG_ELEVATED)
                                .min_size(Vec2::new(0.0, top_btn_h)),
                            )
                            .on_hover_text(&st.device_name)
                            .clicked()
                        {
                            self.audio_modal.open_with(&self.config.audio);
                        }

                        // Font scale quick control: A- [100%] A+ (rendered right-to-left)
                        let mut new_scale: Option<f32> = None;
                        if ui
                            .add_enabled(
                                font_scale < 1.34,
                                Button::new(
                                    RichText::new("A+")
                                        .size(scaled(12.5, font_scale))
                                        .strong(),
                                )
                                .min_size(Vec2::new(32.0, top_btn_h)),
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
                                        .size(scaled(11.5, font_scale))
                                        .monospace()
                                        .color(TEXT_MUTED),
                                )
                                .fill(BG_ELEVATED)
                                .min_size(Vec2::new(42.0, top_btn_h)),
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
                                        .size(scaled(12.0, font_scale))
                                        .strong(),
                                )
                                .min_size(Vec2::new(32.0, top_btn_h)),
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

        // Bottom Bar: Independent Headphone Audio Preview + Video Preview status
        egui::TopBottomPanel::bottom("preview_bar")
            .frame(
                Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .inner_margin(Vec2::new(10.0, 5.0)),
            )
            .show(ctx, |ui| {
                let bar_h = scaled(24.0, font_scale);
                let prev_playing = self.audio.mixer.preview_playing.load(Ordering::Relaxed);
                let prev_pos = self.audio.mixer.preview_pos_frames.load(Ordering::Relaxed);
                let prev_total = self.audio.mixer.preview_total_frames.load(Ordering::Relaxed);
                let prev_sr = self.audio.mixer.preview_sr.load(Ordering::Relaxed).max(8_000);
                let prev_pos_secs = prev_pos as f64 / prev_sr as f64;
                let prev_dur_secs = prev_total as f64 / prev_sr as f64;
                let mut prev_vol = self.audio.mixer.preview_vol();
                let has_prev = prev_total > 0;
                let vid_prev_open = self.video_preview.is_open();

                ui.horizontal_centered(|ui| {
                    draw_pill(
                        ui,
                        "🎧 PREVIEW",
                        DARK_TEXT_ON_ACCENT,
                        if prev_playing { DECK_B } else { TEXT_MUTED },
                        None,
                        scaled(10.5, font_scale),
                    );

                    if self.preview_loading {
                        ui.label(
                            RichText::new("Carregando pré-escuta...")
                                .size(scaled(12.0, font_scale))
                                .color(DECK_B)
                                .italics(),
                        );
                    } else if let Some(title) = &self.preview_title {
                        ui.add(
                            egui::Label::new(
                                RichText::new(title)
                                    .size(scaled(12.0, font_scale))
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            )
                            .truncate(),
                        );
                    } else {
                        ui.label(
                            RichText::new("Clique em 🎧 ou 🎬 em qualquer música/vídeo para pré-visualizar sem mexer nos decks")
                                .size(scaled(11.5, font_scale))
                                .color(TEXT_MUTED),
                        );
                    }

                    if has_prev {
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(if prev_playing { "⏸" } else { "▶" })
                                        .size(scaled(12.0, font_scale))
                                        .color(DECK_B),
                                )
                                .min_size(Vec2::new(28.0, bar_h)),
                            )
                            .clicked()
                        {
                            self.audio.toggle_preview_play();
                        }
                        if ui
                            .add(
                                Button::new(RichText::new("■").size(scaled(12.0, font_scale)).color(WARN_RED))
                                    .min_size(Vec2::new(26.0, bar_h)),
                            )
                            .clicked()
                        {
                            self.audio.stop_preview();
                        }

                        let mut frac = if prev_total > 0 {
                            (prev_pos as f64 / prev_total as f64).clamp(0.0, 1.0) as f32
                        } else {
                            0.0
                        };
                        ui.spacing_mut().slider_width = 160.0;
                        let scrub = ui.add(Slider::new(&mut frac, 0.0..=1.0).show_value(false));
                        if scrub.changed() {
                            self.audio.seek_preview_fraction(frac);
                        }
                        ui.label(
                            RichText::new(format!(
                                "{} / {}",
                                format_time(prev_pos_secs),
                                format_time(prev_dur_secs)
                            ))
                            .size(scaled(11.0, font_scale))
                            .monospace()
                            .color(TEXT_MUTED),
                        );
                    }

                    // Independent Video Preview indicator
                    if vid_prev_open {
                        ui.separator();
                        let vname = self
                            .video_preview
                            .active_file()
                            .and_then(|p| p.file_name())
                            .and_then(|n| n.to_str())
                            .unwrap_or("Vídeo");
                        ui.label(
                            RichText::new(format!("🎬 Vídeo: {vname}"))
                                .size(scaled(11.5, font_scale))
                                .color(DECK_B),
                        );
                        if ui
                            .add(
                                Button::new(
                                    RichText::new("Fechar ✖")
                                        .size(scaled(11.0, font_scale))
                                        .color(WARN_RED),
                                )
                                .min_size(Vec2::new(66.0, bar_h)),
                            )
                            .clicked()
                        {
                            self.video_preview.close();
                        }
                    }

                    // Right side: Preview Volume (double-click = 100%) + Keyboard shortcut hints
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new("Espaço: Play/Pausa • Esc: Fade Out • F1–F8: VH")
                                .size(scaled(10.5, font_scale))
                                .color(TEXT_MUTED),
                        );
                        ui.separator();
                        ui.label(
                            RichText::new(format!("{:>3}%", (prev_vol * 100.0).round() as i32))
                                .size(scaled(11.0, font_scale))
                                .monospace()
                                .color(TEXT_MUTED),
                        );
                        ui.spacing_mut().slider_width = 72.0;
                        let pv_resp = ui
                            .add(
                                Slider::new(&mut prev_vol, 0.0..=1.25)
                                    .show_value(false)
                                    .step_by(0.01),
                            )
                            .on_hover_text("Volume do Preview (duplo clique = 100%)");
                        if pv_resp.double_clicked() {
                            prev_vol = 1.0;
                            self.audio.mixer.set_preview_vol(1.0);
                        } else if pv_resp.changed() {
                            self.audio.mixer.set_preview_vol(prev_vol);
                        }
                        ui.label(
                            RichText::new("Vol")
                                .size(scaled(11.0, font_scale))
                                .color(TEXT_SECONDARY),
                        );
                    });
                });
            });

        // Main central workspace
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG_MAIN).inner_margin(8.0))
            .show(ctx, |ui| {
                // Upper Stage Console Pro: Deck A | Center Console (EQ + LUFS) | Deck B
                let auto_trig = if self.automix.is_active() {
                    Some(self.config.automix.trigger_remaining_secs)
                } else {
                    None
                };

                let total_w = ui.available_width();
                let mixer_w = scaled(348.0, font_scale.max(1.0)).min(410.0);
                let console_h = scaled(236.0, font_scale.max(1.0));
                let deck_w = ((total_w - mixer_w - 16.0) * 0.5).max(280.0);

                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(deck_w, console_h),
                        Layout::top_down(Align::Min),
                        |ui| {
                            if let Some(act) = draw_deck_panel(
                                ui,
                                &self.audio.deck_a,
                                &mut self.deck_a_ui,
                                auto_trig,
                                font_scale,
                                console_h,
                            ) {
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
                            if let Some(act) = draw_deck_panel(
                                ui,
                                &self.audio.deck_b,
                                &mut self.deck_b_ui,
                                auto_trig,
                                font_scale,
                                console_h,
                            ) {
                                self.handle_deck_action(DeckId::B, act);
                            }
                        },
                    );
                });

                ui.add_space(5.0);

                // VH / Carimbo Instant 8-Pad Strip (F1..F8)
                Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(8.0)
                    .inner_margin(Vec2::new(8.0, 4.0))
                    .show(ui, |ui| {
                        let pad_h = scaled(26.0, font_scale);
                        let mut pad_to_assign: Option<usize> = None;
                        let mut pad_to_clear: Option<usize> = None;
                        let mut vh_vol = self.audio.mixer.vh_vol();

                        ui.horizontal(|ui| {
                            draw_pill(
                                ui,
                                "VH / CARIMBO",
                                DARK_TEXT_ON_ACCENT,
                                WARN_AMBER,
                                None,
                                scaled(10.0, font_scale),
                            );

                            let pads_avail = (ui.available_width() - 230.0).max(320.0);
                            let pad_w = ((pads_avail - (VH_PAD_COUNT as f32 - 1.0) * 6.0)
                                / VH_PAD_COUNT as f32)
                                .clamp(56.0, 145.0);

                            for idx in 0..VH_PAD_COUNT {
                                let loaded = self.vh_loaded[idx];
                                let playing = self.audio.mixer.is_vh_playing(idx);
                                let lbl = &self.config.vh_pads[idx].label;
                                let text = if loaded {
                                    format!("F{} {lbl}", idx + 1)
                                } else {
                                    format!("+ F{}", idx + 1)
                                };
                                let (fill, fg, stroke_col) = if playing {
                                    (DECK_A, DARK_TEXT_ON_ACCENT, DECK_A)
                                } else if loaded {
                                    (
                                        Color32::from_rgba_unmultiplied(245, 158, 11, 24),
                                        TEXT_PRIMARY,
                                        DECK_A,
                                    )
                                } else {
                                    (BG_INPUT, TEXT_MUTED, BORDER_SUBTLE)
                                };
                                let resp = ui
                                    .add(
                                        Button::new(
                                            RichText::new(text)
                                                .size(scaled(11.0, font_scale))
                                                .strong()
                                                .color(fg),
                                        )
                                        .wrap_mode(egui::TextWrapMode::Truncate)
                                        .fill(fill)
                                        .stroke(Stroke::new(1.0_f32, stroke_col))
                                        .min_size(Vec2::new(pad_w, pad_h)),
                                    )
                                    .on_hover_text(if loaded {
                                        format!(
                                            "Disparar VH '{}' (Tecla F{})\nBotão direito: trocar ou limpar",
                                            lbl,
                                            idx + 1
                                        )
                                    } else {
                                        format!("Clique para carregar um áudio de VH / Carimbo no Pad F{}", idx + 1)
                                    });
                                if resp.clicked() {
                                    if loaded {
                                        self.audio.trigger_vh_pad(idx);
                                    } else {
                                        pad_to_assign = Some(idx);
                                    }
                                }
                                resp.context_menu(|ui| {
                                    if ui.button("📂 Escolher áudio de VH / Carimbo...").clicked() {
                                        pad_to_assign = Some(idx);
                                        ui.close();
                                    }
                                    if loaded && ui.button("✖ Limpar Pad").clicked() {
                                        pad_to_clear = Some(idx);
                                        ui.close();
                                    }
                                });
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                // Stop all VH
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new("■ VH")
                                                .size(scaled(10.5, font_scale))
                                                .strong()
                                                .color(WARN_RED),
                                        )
                                        .min_size(Vec2::new(40.0, pad_h)),
                                    )
                                    .on_hover_text("Parar todos os VHs / Carimbos")
                                    .clicked()
                                {
                                    self.audio.stop_all_vh();
                                }

                                // Auto-Duck toggle
                                let duck = self.config.vh_auto_duck;
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new("DUCK")
                                                .size(scaled(10.5, font_scale))
                                                .strong()
                                                .color(if duck { DARK_TEXT_ON_ACCENT } else { TEXT_MUTED }),
                                        )
                                        .fill(if duck { KEY_LOCK_GREEN } else { BG_ELEVATED })
                                        .min_size(Vec2::new(44.0, pad_h)),
                                    )
                                    .on_hover_text("Abaixa suavemente o playback enquanto o VH/Carimbo fala")
                                    .clicked()
                                {
                                    self.config.vh_auto_duck = !duck;
                                    self.audio
                                        .mixer
                                        .vh_auto_duck
                                        .store(self.config.vh_auto_duck, Ordering::Release);
                                    let _ = self.config.save();
                                }

                                // VH Volume (double-click = 100%)
                                ui.spacing_mut().slider_width = 64.0;
                                let v_resp = ui
                                    .add(
                                        Slider::new(&mut vh_vol, 0.0..=1.25)
                                            .show_value(false)
                                            .step_by(0.01),
                                    )
                                    .on_hover_text("Volume dos VHs / Carimbos (duplo clique = 100%)");
                                if v_resp.double_clicked() {
                                    vh_vol = 1.0;
                                    self.audio.mixer.set_vh_vol(1.0);
                                    self.config.vh_volume = 1.0;
                                    let _ = self.config.save();
                                } else if v_resp.changed() {
                                    self.audio.mixer.set_vh_vol(vh_vol);
                                    self.config.vh_volume = vh_vol;
                                    let _ = self.config.save();
                                }
                            });
                        });

                        if let Some(idx) = pad_to_assign {
                            self.assign_vh_pad_dialog(idx);
                        }
                        if let Some(idx) = pad_to_clear {
                            self.clear_vh_pad(idx);
                        }
                    });

                ui.add_space(5.0);

                // Lower Browser: Pastas do HD Explorer (ALWAYS visible!), Biblioteca & Playlists
                let ref_bpm = self.reference_bpm_for_filter();
                let pending_bpm = self.analyzer.pending_count();
                let browser_actions = draw_browser_panel(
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
                );
                self.handle_browser_actions(browser_actions);
            });

        // Audio / ASIO Settings Modal
        if let Some(new_audio_cfg) = self.audio_modal.show(ctx, &mut self.audio) {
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

        // Low-CPU repaint budget for Core i3: 30 FPS when active, 0% CPU when idle
        let is_active = self.audio.deck_a.shared.playing.load(Ordering::Relaxed)
            || self.audio.deck_b.shared.playing.load(Ordering::Relaxed)
            || self.audio.mixer.preview_playing.load(Ordering::Relaxed)
            || self.audio.mixer.vh_active_mask.load(Ordering::Relaxed) != 0
            || self.deck_a_ui.loading
            || self.deck_b_ui.loading
            || self.preview_loading
            || self.automix.is_active()
            || self.scan_rx.is_some()
            || self.analyzer.pending_count() > 0;
        if is_active {
            ctx.request_repaint_after(Duration::from_millis(33));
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
            choose_deck_for_double_click(false, false, true, true, Some(DeckId::B)),
            Some(DeckId::A)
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
}

