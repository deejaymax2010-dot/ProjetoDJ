pub mod db;
pub mod fs_browser;

use crate::library::db::{LibraryDb, NewTrack, TrackRecord};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{Accessor, ItemKey};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};
use walkdir::WalkDir;

#[derive(Clone, Debug)]
pub enum ScanProgress {
    Started { total_dirs: usize },
    ScannedFile { count: usize, current_file: String },
    Finished { imported: usize, failed: usize },
}

pub fn strip_windows_verbatim_prefix(raw: &str) -> String {
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        raw.strip_prefix(r"\\?\").unwrap_or(raw).to_string()
    }
}

pub fn canonical_path_string(path: &Path) -> String {
    let raw = path
        .canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_string();
    strip_windows_verbatim_prefix(&raw)
}

pub fn display_path_string(path: &Path) -> String {
    strip_windows_verbatim_prefix(&path.to_string_lossy())
}

pub fn is_supported_audio_ext(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "aiff" | "aif" | "opus"
    )
}

pub fn is_supported_video_ext(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp4" | "m4v" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "flv" | "mpg" | "mpeg"
    )
}

pub fn is_supported_media_ext(path: &Path) -> bool {
    is_supported_audio_ext(path) || is_supported_video_ext(path)
}

fn parse_bpm_str(raw: &str) -> Option<f64> {
    let cleaned = raw.trim().replace(',', ".");
    let val = cleaned.parse::<f64>().ok()?;
    if val.is_finite() && (40.0..=260.0).contains(&val) {
        Some((val * 10.0).round() / 10.0)
    } else {
        None
    }
}

fn extract_metadata(path: &Path) -> (String, String, String, f64, Option<f64>) {
    let fallback_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Sem título")
        .to_string();

    if is_supported_video_ext(path) {
        return (fallback_title, "Vídeo".to_string(), String::new(), 0.0, None);
    }

    let Ok(tagged_file) = lofty::read_from_path(path) else {
        return (fallback_title, String::new(), String::new(), 0.0, None);
    };

    let duration_secs = tagged_file.properties().duration().as_secs_f64();
    let tag = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag());

    let mut title = fallback_title;
    let mut artist = String::new();
    let mut album = String::new();
    let mut bpm = None;

    if let Some(t) = tag {
        if let Some(val) = t.title() {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                title = trimmed.to_string();
            }
        }
        if let Some(val) = t.artist() {
            artist = val.trim().to_string();
        }
        if let Some(val) = t.album() {
            album = val.trim().to_string();
        }
        if let Some(bpm_str) = t
            .get_string(ItemKey::Bpm)
            .or_else(|| t.get_string(ItemKey::IntegerBpm))
        {
            bpm = parse_bpm_str(bpm_str);
        }
    }

    // Fallback: parse "Artist - Title" from filename when artist tag is empty
    if artist.is_empty()
        && let Some((a, t)) = title.split_once(" - ")
    {
        let a = a.trim();
        let t = t.trim();
        if !a.is_empty() && !t.is_empty() {
            artist = a.to_string();
            title = t.to_string();
        }
    }

    (title, artist, album, duration_secs, bpm)
}

pub fn index_single_file(db: &LibraryDb, path: &Path) -> anyhow::Result<TrackRecord> {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let path_str = strip_windows_verbatim_prefix(&canonical.to_string_lossy());

    if let Some(existing) = db.get_track_by_path(&path_str)? {
        return Ok(existing);
    }

    let filename = canonical
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&path_str)
        .to_string();

    let file_mtime = std::fs::metadata(&canonical)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let (title, artist, album, duration_secs, bpm) = extract_metadata(&canonical);
    let bpm_source = if bpm.is_some() { "tag" } else { "none" };

    let id = db.upsert_track(&NewTrack {
        path: &path_str,
        filename: &filename,
        title: &title,
        artist: &artist,
        album: &album,
        duration_secs,
        bpm,
        bpm_source,
        file_mtime,
    })?;

    db.get_track(id)?
        .ok_or_else(|| anyhow::anyhow!("Faixa não encontrada após indexação"))
}

pub fn scan_folders_bg(
    db_path: PathBuf,
    folders: Vec<String>,
    tx: Sender<ScanProgress>,
    io_paused: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    std::thread::Builder::new()
        .name("rustdj-scanner".to_string())
        .spawn(move || {
            let _ = tx.send(ScanProgress::Started {
                total_dirs: folders.len(),
            });

            let db = match LibraryDb::open(&db_path) {
                Ok(db) => db,
                Err(err) => {
                    log::error!("Scanner não conseguiu abrir SQLite: {err}");
                    let _ = tx.send(ScanProgress::Finished {
                        imported: 0,
                        failed: 1,
                    });
                    return;
                }
            };

            let existing_mtimes = db.get_all_path_mtimes().unwrap_or_default();
            let mut imported = 0usize;
            let mut failed = 0usize;

            for folder in folders {
                for entry in WalkDir::new(&folder)
                    .follow_links(true)
                    .into_iter()
                    .filter_map(|e| e.ok())
                {
                    // Yield disk & SQLite immediately whenever a deck is loading a track
                    while io_paused.load(std::sync::atomic::Ordering::Acquire) {
                        std::thread::sleep(std::time::Duration::from_millis(25));
                    }

                    if !entry.file_type().is_file() {
                        continue;
                    }
                    let path = entry.path();
                    if !is_supported_media_ext(path) {
                        continue;
                    }

                    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
                    let path_str = strip_windows_verbatim_prefix(&canonical.to_string_lossy());

                    let file_mtime = entry
                        .metadata()
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);

                    // Fast path: skip re-parsing tags & SQLite writes for unchanged files
                    if file_mtime > 0
                        && existing_mtimes.get(&path_str).copied() == Some(file_mtime)
                    {
                        imported += 1;
                        continue;
                    }

                    let filename = canonical
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&path_str)
                        .to_string();

                    let (title, artist, album, duration_secs, bpm) = extract_metadata(&canonical);
                    let bpm_source = if bpm.is_some() { "tag" } else { "none" };

                    match db.upsert_track(&NewTrack {
                        path: &path_str,
                        filename: &filename,
                        title: &title,
                        artist: &artist,
                        album: &album,
                        duration_secs,
                        bpm,
                        bpm_source,
                        file_mtime,
                    }) {
                        Ok(_) => {
                            imported += 1;
                            if imported % 15 == 1 {
                                let _ = tx.send(ScanProgress::ScannedFile {
                                    count: imported,
                                    current_file: filename,
                                });
                            }
                        }
                        Err(err) => {
                            failed += 1;
                            log::warn!("Falha ao indexar {:?}: {err}", canonical);
                        }
                    }
                }
            }

            let _ = tx.send(ScanProgress::Finished { imported, failed });
        })
        .expect("Falha ao criar thread de scanner");
}

#[derive(Clone, Debug, Default)]
pub struct WatchBatch {
    /// Newly indexed or updated audio tracks needing BPM analysis `(track_id, canonical_path)`.
    pub needs_bpm: Vec<(i64, String)>,
    pub updated: usize,
    pub removed: usize,
}

enum WatchCmd {
    SetFolders(Vec<String>),
}

/// Resolves the normalized canonical path string stored in SQLite even after the
/// file has been deleted from disk (without Windows `\\?\` verbatim prefixes).
fn resolve_deleted_canonical_path(path: &Path) -> String {
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(canon_parent) = parent.canonicalize()
    {
        return strip_windows_verbatim_prefix(&canon_parent.join(name).to_string_lossy());
    }
    strip_windows_verbatim_prefix(&path.to_string_lossy())
}

fn upsert_changed_file(db: &LibraryDb, path: &Path) -> anyhow::Result<Option<(i64, String, bool)>> {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let path_str = strip_windows_verbatim_prefix(&canonical.to_string_lossy());
    let file_mtime = std::fs::metadata(&canonical)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    if let Some(existing) = db.get_track_by_path(&path_str)?
        && file_mtime > 0
        && existing.file_mtime == file_mtime
    {
        return Ok(None);
    }

    let filename = canonical
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&path_str)
        .to_string();
    let (title, artist, album, duration_secs, bpm) = extract_metadata(&canonical);
    let bpm_source = if bpm.is_some() { "tag" } else { "none" };

    let id = db.upsert_track(&NewTrack {
        path: &path_str,
        filename: &filename,
        title: &title,
        artist: &artist,
        album: &album,
        duration_secs,
        bpm,
        bpm_source,
        file_mtime,
    })?;

    let needs_bpm = bpm.is_none() && !is_supported_video_ext(&canonical);
    Ok(Some((id, path_str, needs_bpm)))
}

/// Lightweight incremental filesystem watcher for saved music folders using `notify`.
/// Debounces bursts of OS file events (500ms) so copying/moving tracks updates SQLite
/// & FTS5 automatically without re-scanning entire drives.
pub struct FolderWatcher {
    cmd_tx: Sender<WatchCmd>,
    pub event_rx: Receiver<WatchBatch>,
}

impl FolderWatcher {
    pub fn start(
        db_path: PathBuf,
        initial_folders: Vec<String>,
        io_paused: Arc<AtomicBool>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = unbounded::<WatchCmd>();
        let (event_tx, event_rx) = unbounded::<WatchBatch>();

        std::thread::Builder::new()
            .name("rustdj-watcher".to_string())
            .spawn(move || {
                let db = match LibraryDb::open(&db_path) {
                    Ok(db) => db,
                    Err(err) => {
                        log::error!("Watcher falhou ao abrir SQLite: {err}");
                        return;
                    }
                };

                let (raw_tx, raw_rx) = unbounded::<PathBuf>();
                let watcher_res: notify::Result<RecommendedWatcher> =
                    notify::recommended_watcher(move |res: notify::Result<Event>| {
                        if let Ok(event) = res
                            && matches!(
                                event.kind,
                                EventKind::Create(_)
                                    | EventKind::Modify(_)
                                    | EventKind::Remove(_)
                            )
                        {
                            for p in event.paths {
                                if is_supported_media_ext(&p) {
                                    let _ = raw_tx.send(p);
                                }
                            }
                        }
                    });

                let Ok(mut watcher) = watcher_res else {
                    log::warn!("Watcher de pastas indisponível neste sistema");
                    return;
                };

                let mut watched_dirs: HashSet<PathBuf> = HashSet::new();
                let sync_watches =
                    |w: &mut RecommendedWatcher, watched: &mut HashSet<PathBuf>, folders: &[String]| {
                        let desired: HashSet<PathBuf> = folders
                            .iter()
                            .map(PathBuf::from)
                            .filter(|p| p.is_dir())
                            .collect();
                        let to_remove: Vec<PathBuf> =
                            watched.difference(&desired).cloned().collect();
                        for p in to_remove {
                            let _ = w.unwatch(&p);
                            watched.remove(&p);
                        }
                        for p in desired {
                            if !watched.contains(&p)
                                && w.watch(&p, RecursiveMode::Recursive).is_ok()
                            {
                                watched.insert(p);
                            }
                        }
                    };

                sync_watches(&mut watcher, &mut watched_dirs, &initial_folders);

                let mut pending_paths: HashSet<PathBuf> = HashSet::new();
                let mut last_event_at = Instant::now();
                const DEBOUNCE: Duration = Duration::from_millis(500);

                loop {
                    // Check folder config updates non-blockingly and exit if owner dropped
                    loop {
                        match cmd_rx.try_recv() {
                            Ok(WatchCmd::SetFolders(new_folders)) => {
                                sync_watches(&mut watcher, &mut watched_dirs, &new_folders);
                            }
                            Err(crossbeam_channel::TryRecvError::Empty) => break,
                            Err(crossbeam_channel::TryRecvError::Disconnected) => return,
                        }
                    }

                    let wait = if pending_paths.is_empty() {
                        Duration::from_millis(400)
                    } else {
                        Duration::from_millis(120)
                    };

                    match raw_rx.recv_timeout(wait) {
                        Ok(p) => {
                            pending_paths.insert(p);
                            last_event_at = Instant::now();
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }

                    // Drain any extra queued raw events immediately
                    while let Ok(p) = raw_rx.try_recv() {
                        pending_paths.insert(p);
                        last_event_at = Instant::now();
                    }

                    if !pending_paths.is_empty() && last_event_at.elapsed() >= DEBOUNCE {
                        while io_paused.load(Ordering::Acquire) {
                            std::thread::sleep(Duration::from_millis(40));
                        }

                        let mut batch = WatchBatch::default();
                        let paths: Vec<PathBuf> = pending_paths.drain().collect();
                        for path in paths {
                            if path.is_file() {
                                if let Ok(Some((id, canon, needs_bpm))) =
                                    upsert_changed_file(&db, &path)
                                {
                                    batch.updated += 1;
                                    if needs_bpm {
                                        batch.needs_bpm.push((id, canon));
                                    }
                                }
                            } else {
                                let canon_del = resolve_deleted_canonical_path(&path);
                                let raw_del = path.to_string_lossy().to_string();
                                let removed_canon =
                                    db.delete_track_by_path(&canon_del).unwrap_or(false);
                                let removed_raw = if !removed_canon && raw_del != canon_del {
                                    db.delete_track_by_path(&raw_del).unwrap_or(false)
                                } else {
                                    false
                                };
                                if removed_canon || removed_raw {
                                    batch.removed += 1;
                                }
                            }
                        }

                        if batch.updated > 0 || batch.removed > 0 {
                            let _ = event_tx.send(batch);
                        }
                    }
                }
            })
            .expect("Falha ao criar thread de monitoramento de pastas");

        Self { cmd_tx, event_rx }
    }

    pub fn update_folders(&self, folders: Vec<String>) {
        let _ = self.cmd_tx.send(WatchCmd::SetFolders(folders));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strip_windows_verbatim_prefix() {
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\C:\Users\dj\Music\song.mp3"),
            r"C:\Users\dj\Music\song.mp3"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\server\share\set.wav"),
            r"\\server\share\set.wav"
        );
        assert_eq!(
            strip_windows_verbatim_prefix("/home/dj/music/song.mp3"),
            "/home/dj/music/song.mp3"
        );
    }
}
