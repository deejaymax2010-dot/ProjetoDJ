use crate::library::db::{LibraryDb, TrackRecord};
use crate::library::{
    canonical_path_string, display_path_string, is_supported_media_ext, is_supported_video_ext,
};
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HdFolderEntry {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct HdAudioFileEntry {
    pub path: PathBuf,
    pub canonical_path: String,
    pub filename: String,
    pub stem: String,
    pub ext_upper: String,
    pub is_video: bool,
    pub size_bytes: u64,
    pub db_track: Option<TrackRecord>,
}

enum FsBrowserReq {
    ReadDir { req_id: u64, dir: PathBuf },
    ListSubdirs { dir: PathBuf },
    RefreshExpanded { dirs: Vec<PathBuf> },
}

enum FsBrowserResp {
    DirLoaded {
        req_id: u64,
        dir: PathBuf,
        result: Result<(Vec<HdFolderEntry>, Vec<HdAudioFileEntry>), String>,
    },
    SubdirsLoaded {
        dir: PathBuf,
        subdirs: Vec<HdFolderEntry>,
    },
}

pub struct HdBrowserState {
    pub current_dir: Option<PathBuf>,
    pub path_input: String,
    pub filter_query: String,
    pub drives: Vec<HdFolderEntry>,
    pub shortcuts: Vec<HdFolderEntry>,
    pub subdirs: Vec<HdFolderEntry>,
    pub audio_files: Vec<HdAudioFileEntry>,
    pub expanded_dirs: BTreeSet<PathBuf>,
    pub children_cache: HashMap<PathBuf, Vec<HdFolderEntry>>,
    pub history_back: Vec<PathBuf>,
    pub loading_dir: bool,
    pub error: Option<String>,
    active_req_id: u64,
    req_tx: Sender<FsBrowserReq>,
    resp_rx: Receiver<FsBrowserResp>,
}

#[cfg(target_os = "windows")]
pub fn list_drives() -> Vec<HdFolderEntry> {
    let mut drives = Vec::new();
    for letter in b'C'..=b'Z' {
        let ch = letter as char;
        let root = PathBuf::from(format!("{ch}:\\"));
        if root.is_dir() {
            drives.push(HdFolderEntry {
                name: format!("Unidade ({ch}:)"),
                path: root,
            });
        }
    }
    drives
}

#[cfg(not(target_os = "windows"))]
pub fn list_drives() -> Vec<HdFolderEntry> {
    let mut drives = vec![HdFolderEntry {
        name: "Disco (/)".to_string(),
        path: PathBuf::from("/"),
    }];
    let mut seen = BTreeSet::new();
    seen.insert(PathBuf::from("/"));

    for base in ["/media", "/mnt", "/run/media"] {
        let base_path = Path::new(base);
        let Ok(entries) = fs::read_dir(base_path) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            if base == "/run/media"
                && let Ok(sub_entries) = fs::read_dir(&p)
            {
                let mut pushed_nested = false;
                for sub in sub_entries.flatten() {
                    let sp = sub.path();
                    if sp.is_dir() && seen.insert(sp.clone()) {
                        let label = sp
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("Unidade")
                            .to_string();
                        drives.push(HdFolderEntry { name: label, path: sp });
                        pushed_nested = true;
                    }
                }
                if pushed_nested {
                    continue;
                }
            }
            if seen.insert(p.clone()) {
                let label = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Unidade")
                    .to_string();
                drives.push(HdFolderEntry { name: label, path: p });
            }
        }
    }

    drives
}

pub fn list_shortcuts() -> Vec<HdFolderEntry> {
    let candidates: [(&str, Option<PathBuf>); 6] = [
        ("Músicas", dirs::audio_dir()),
        ("Vídeos", dirs::video_dir()),
        ("Downloads", dirs::download_dir()),
        ("Área de Trabalho", dirs::desktop_dir()),
        ("Documentos", dirs::document_dir()),
        ("Usuário", dirs::home_dir()),
    ];

    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (label, maybe_path) in candidates {
        if let Some(p) = maybe_path
            && p.is_dir()
            && seen.insert(p.clone())
        {
            out.push(HdFolderEntry {
                name: label.to_string(),
                path: p,
            });
        }
    }
    out
}

pub fn should_hide_dir(name: &str) -> bool {
    if name.starts_with('.') {
        return true;
    }
    matches!(
        name.to_ascii_lowercase().as_str(),
        "$recycle.bin"
            | "system volume information"
            | "config.msi"
            | "recovery"
            | "$windows.~bt"
            | "$windows.~ws"
            | "msocache"
            | "perflogs"
    )
}

pub fn list_subdirs(dir: &Path) -> Result<Vec<HdFolderEntry>, String> {
    let rd = fs::read_dir(dir)
        .map_err(|e| format!("Sem acesso a {}: {e}", display_path_string(dir)))?;
    let mut subdirs = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if should_hide_dir(&name) {
            continue;
        }
        subdirs.push(HdFolderEntry { name, path: p });
    }
    subdirs.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(subdirs)
}

pub fn read_dir_contents(
    dir: &Path,
    db: &LibraryDb,
) -> Result<(Vec<HdFolderEntry>, Vec<HdAudioFileEntry>), String> {
    let rd = fs::read_dir(dir)
        .map_err(|e| format!("Sem acesso a {}: {e}", display_path_string(dir)))?;

    // Canonicalize the parent directory ONCE instead of calling GetFinalPathNameByHandleW
    // on every single media file inside the folder.
    let canonical_dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());

    let mut subdirs = Vec::new();
    let mut files = Vec::new();
    let mut canonical_paths = Vec::new();

    for entry in rd.flatten() {
        let p = entry.path();
        let file_name_os = entry.file_name();
        let name = file_name_os.to_string_lossy().to_string();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() || (ft.is_symlink() && p.is_dir()) {
            if !should_hide_dir(&name) {
                subdirs.push(HdFolderEntry { name, path: p });
            }
        } else if (ft.is_file() || (ft.is_symlink() && p.is_file())) && is_supported_media_ext(&p) {
            let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&name)
                .to_string();
            let ext_upper = p
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_uppercase())
                .unwrap_or_default();
            let is_video = is_supported_video_ext(&p);
            let canonical_path = if ft.is_symlink() {
                canonical_path_string(&p)
            } else {
                canonical_dir.join(&file_name_os).to_string_lossy().to_string()
            };
            canonical_paths.push(canonical_path.clone());

            files.push(HdAudioFileEntry {
                path: p,
                canonical_path,
                filename: name,
                stem,
                ext_upper,
                is_video,
                size_bytes,
                db_track: None,
            });
        }
    }

    if let Ok(mut db_map) = db.get_tracks_by_paths(&canonical_paths) {
        for entry in &mut files {
            entry.db_track = db_map.remove(&entry.canonical_path);
        }
    }

    subdirs.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    files.sort_by(|a, b| {
        a.filename
            .to_ascii_lowercase()
            .cmp(&b.filename.to_ascii_lowercase())
            .then_with(|| a.filename.cmp(&b.filename))
    });

    Ok((subdirs, files))
}

pub fn path_breadcrumbs(path: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut acc = PathBuf::new();

    for comp in path.components() {
        match comp {
            Component::Prefix(pre) => {
                acc.push(pre.as_os_str());
            }
            Component::RootDir => {
                acc.push(comp.as_os_str());
                let label = display_path_string(&acc);
                let label = if label.is_empty() {
                    "/".to_string()
                } else {
                    label
                };
                out.push((label, acc.clone()));
            }
            Component::Normal(seg) => {
                acc.push(seg);
                if out.is_empty() {
                    out.push((display_path_string(&acc), acc.clone()));
                } else {
                    out.push((seg.to_string_lossy().to_string(), acc.clone()));
                }
            }
            Component::CurDir | Component::ParentDir => {}
        }
    }

    if out.is_empty() {
        let s = display_path_string(path);
        if !s.is_empty() {
            out.push((s, path.to_path_buf()));
        }
    }

    out
}

pub fn format_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.0} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

impl HdBrowserState {
    pub fn new(initial_dir: Option<&Path>, db_path: PathBuf) -> Self {
        let drives = list_drives();
        let shortcuts = list_shortcuts();
        let start_dir = initial_dir
            .filter(|p| p.is_dir())
            .map(|p| p.to_path_buf())
            .or_else(|| shortcuts.first().map(|s| s.path.clone()))
            .or_else(|| drives.first().map(|d| d.path.clone()));

        let (req_tx, req_rx) = unbounded::<FsBrowserReq>();
        let (resp_tx, resp_rx) = unbounded::<FsBrowserResp>();

        std::thread::Builder::new()
            .name("rustdj-fs-browser".to_string())
            .spawn(move || {
                let db = LibraryDb::open(&db_path).ok();
                while let Ok(mut req) = req_rx.recv() {
                    // Coalesce burst ReadDir requests: if the user clicked another folder
                    // while we were busy, skip directly to the latest ReadDir.
                    let mut pending_other = Vec::new();
                    while let Ok(next_req) = req_rx.try_recv() {
                        match (&req, &next_req) {
                            (FsBrowserReq::ReadDir { .. }, FsBrowserReq::ReadDir { .. }) => {
                                req = next_req;
                            }
                            _ => pending_other.push(next_req),
                        }
                    }

                    let mut batch = Vec::with_capacity(1 + pending_other.len());
                    batch.push(req);
                    batch.extend(pending_other);

                    for item in batch {
                        match item {
                            FsBrowserReq::ReadDir { req_id, dir } => {
                                let result = if !dir.is_dir() {
                                    Err(format!(
                                        "Pasta não encontrada: {}",
                                        display_path_string(&dir)
                                    ))
                                } else if let Some(ref db_conn) = db {
                                    read_dir_contents(&dir, db_conn)
                                } else {
                                    // Fallback if SQLite failed to open
                                    match LibraryDb::open_in_memory() {
                                        Ok(mem) => read_dir_contents(&dir, &mem),
                                        Err(e) => Err(format!("Erro ao ler pasta: {e}")),
                                    }
                                };
                                let _ = resp_tx.send(FsBrowserResp::DirLoaded {
                                    req_id,
                                    dir,
                                    result,
                                });
                            }
                            FsBrowserReq::ListSubdirs { dir } => {
                                if let Ok(subdirs) = list_subdirs(&dir) {
                                    let _ = resp_tx.send(FsBrowserResp::SubdirsLoaded {
                                        dir,
                                        subdirs,
                                    });
                                }
                            }
                            FsBrowserReq::RefreshExpanded { dirs } => {
                                for dir in dirs {
                                    if let Ok(subdirs) = list_subdirs(&dir) {
                                        let _ = resp_tx.send(FsBrowserResp::SubdirsLoaded {
                                            dir,
                                            subdirs,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            })
            .expect("Falha ao criar thread do navegador de HD");

        let mut state = Self {
            current_dir: None,
            path_input: String::new(),
            filter_query: String::new(),
            drives,
            shortcuts,
            subdirs: Vec::new(),
            audio_files: Vec::new(),
            expanded_dirs: BTreeSet::new(),
            children_cache: HashMap::new(),
            history_back: Vec::new(),
            loading_dir: false,
            error: None,
            active_req_id: 0,
            req_tx,
            resp_rx,
        };

        if let Some(dir) = start_dir {
            state.navigate_to(dir, false);
        }
        state
    }

    pub fn navigate_to(&mut self, dir: PathBuf, push_history: bool) {
        let target = PathBuf::from(display_path_string(&dir));
        if push_history
            && let Some(prev) = &self.current_dir
            && prev != &target
        {
            if self.history_back.len() >= 32 {
                self.history_back.remove(0);
            }
            self.history_back.push(prev.clone());
        }
        self.path_input = display_path_string(&target);
        self.current_dir = Some(target.clone());
        self.error = None;
        self.loading_dir = true;
        self.active_req_id = self.active_req_id.wrapping_add(1);
        let _ = self.req_tx.send(FsBrowserReq::ReadDir {
            req_id: self.active_req_id,
            dir: target,
        });
    }

    /// Drains completed background directory listings without blocking the UI thread.
    pub fn poll_results(&mut self) -> bool {
        let mut changed = false;
        while let Ok(resp) = self.resp_rx.try_recv() {
            match resp {
                FsBrowserResp::DirLoaded {
                    req_id,
                    dir,
                    result,
                } => {
                    if req_id != self.active_req_id {
                        continue;
                    }
                    self.loading_dir = false;
                    changed = true;
                    match result {
                        Ok((subdirs, files)) => {
                            self.path_input = display_path_string(&dir);
                            self.children_cache.insert(dir.clone(), subdirs.clone());
                            self.subdirs = subdirs;
                            self.audio_files = files;
                            self.current_dir = Some(dir);
                            self.error = None;
                        }
                        Err(err) => {
                            self.error = Some(err);
                        }
                    }
                }
                FsBrowserResp::SubdirsLoaded { dir, subdirs } => {
                    self.children_cache.insert(dir, subdirs);
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn go_up(&mut self) {
        if let Some(parent) = self
            .current_dir
            .as_ref()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
        {
            self.navigate_to(parent, true);
        }
    }

    pub fn go_back(&mut self) {
        if let Some(prev) = self.history_back.pop() {
            self.navigate_to(prev, false);
        }
    }

    pub fn refresh(&mut self) {
        self.drives = list_drives();
        self.shortcuts = list_shortcuts();
        self.children_cache.clear();
        let expanded: Vec<PathBuf> = self.expanded_dirs.iter().cloned().collect();
        if !expanded.is_empty() {
            let _ = self
                .req_tx
                .send(FsBrowserReq::RefreshExpanded { dirs: expanded });
        }
        if let Some(cur) = self.current_dir.clone() {
            self.navigate_to(cur, false);
        }
    }

    pub fn sync_db_tracks(&mut self, db: &LibraryDb) {
        let paths: Vec<String> = self
            .audio_files
            .iter()
            .map(|e| e.canonical_path.clone())
            .collect();
        if let Ok(mut db_map) = db.get_tracks_by_paths(&paths) {
            for entry in &mut self.audio_files {
                entry.db_track = db_map.remove(&entry.canonical_path);
            }
        }
    }

    pub fn find_db_track(&self, path: &Path) -> Option<TrackRecord> {
        self.audio_files
            .iter()
            .find(|e| e.path == path)
            .and_then(|e| e.db_track.clone())
    }

    pub fn update_entry_track(&mut self, path: &Path, track: TrackRecord) {
        if let Some(entry) = self.audio_files.iter_mut().find(|e| e.path == path) {
            entry.db_track = Some(track);
        }
    }

    pub fn toggle_expand(&mut self, dir: &Path) {
        if self.expanded_dirs.contains(dir) {
            self.expanded_dirs.remove(dir);
        } else {
            self.expanded_dirs.insert(dir.to_path_buf());
            if !self.children_cache.contains_key(dir) {
                let _ = self.req_tx.send(FsBrowserReq::ListSubdirs {
                    dir: dir.to_path_buf(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::db::NewTrack;

    #[test]
    fn should_hide_dir_filters_hidden_and_windows_system_dirs() {
        assert!(should_hide_dir(".git"));
        assert!(should_hide_dir(".hidden"));
        assert!(should_hide_dir("$RECYCLE.BIN"));
        assert!(should_hide_dir("System Volume Information"));
        assert!(!should_hide_dir("Musicas"));
        assert!(!should_hide_dir("Set 2026"));
    }

    #[test]
    fn format_file_size_formats_cleanly() {
        assert_eq!(format_file_size(512), "512 B");
        assert_eq!(format_file_size(2048), "2 KB");
        assert_eq!(format_file_size(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_file_size(2 * 1024 * 1024 * 1024), "2.00 GB");
    }

    #[test]
    #[cfg(not(target_os = "windows"))]
    fn path_breadcrumbs_builds_unix_segments() {
        let crumbs = path_breadcrumbs(Path::new("/home/dj/musicas"));
        assert_eq!(crumbs.len(), 4);
        assert_eq!(crumbs[0].0, "/");
        assert_eq!(crumbs[0].1, PathBuf::from("/"));
        assert_eq!(crumbs[1].0, "home");
        assert_eq!(crumbs[2].0, "dj");
        assert_eq!(crumbs[3].0, "musicas");
        assert_eq!(crumbs[3].1, PathBuf::from("/home/dj/musicas"));
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn path_breadcrumbs_builds_windows_segments() {
        let crumbs = path_breadcrumbs(Path::new(r"C:\Users\jailm\Documents\Gemini\ProjetoDJ"));
        assert_eq!(crumbs.len(), 6);
        assert_eq!(crumbs[0].0, r"C:\");
        assert_eq!(crumbs[0].1, PathBuf::from(r"C:\"));
        assert_eq!(crumbs[1].0, "Users");
        assert_eq!(crumbs[5].0, "ProjetoDJ");
        assert_eq!(
            crumbs[5].1,
            PathBuf::from(r"C:\Users\jailm\Documents\Gemini\ProjetoDJ")
        );
    }

    #[test]
    fn read_dir_contents_lists_subdirs_and_indexed_audio() {
        let base = std::env::temp_dir().join(format!(
            "rustdj_fs_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(base.join("House")).unwrap();
        fs::create_dir_all(base.join(".git")).unwrap();
        fs::write(base.join("track_a.mp3"), b"fake-mp3").unwrap();
        fs::write(base.join("readme.txt"), b"ignore").unwrap();

        let db = LibraryDb::open_in_memory().unwrap();
        let canonical_mp3 = canonical_path_string(&base.join("track_a.mp3"));
        db.upsert_track(&NewTrack {
            path: &canonical_mp3,
            filename: "track_a.mp3",
            title: "Track A",
            artist: "DJ Teste",
            album: "",
            duration_secs: 210.0,
            bpm: Some(128.0),
            bpm_source: "tag",
            file_mtime: 1,
        })
        .unwrap();

        let (subdirs, files) = read_dir_contents(&base, &db).unwrap();
        assert_eq!(subdirs.len(), 1);
        assert_eq!(subdirs[0].name, "House");

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].filename, "track_a.mp3");
        assert_eq!(files[0].ext_upper, "MP3");
        let indexed = files[0].db_track.as_ref().expect("db track joined");
        assert_eq!(indexed.title, "Track A");
        assert_eq!(indexed.bpm, Some(128.0));

        let _ = fs::remove_dir_all(&base);
    }
}
