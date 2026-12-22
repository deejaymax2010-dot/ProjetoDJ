pub mod db;
pub mod fs_browser;

use crate::library::db::{LibraryDb, NewTrack, TrackRecord};
use crossbeam_channel::Sender;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{Accessor, ItemKey};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

#[derive(Clone, Debug)]
pub enum ScanProgress {
    Started { total_dirs: usize },
    ScannedFile { count: usize, current_file: String },
    Finished { imported: usize, failed: usize },
}

pub fn canonical_path_string(path: &Path) -> String {
    path.canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_string()
}

pub fn display_path_string(path: &Path) -> String {
    let raw = path.to_string_lossy();
    raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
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
    let path_str = canonical.to_string_lossy().to_string();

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
                    let path_str = canonical.to_string_lossy().to_string();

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
