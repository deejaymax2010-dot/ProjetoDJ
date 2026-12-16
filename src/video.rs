use crate::audio::deck::DeckId;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

pub struct FloatingVideoPlayer {
    child: Option<Child>,
    ipc_path: String,
    active_deck: Option<DeckId>,
    active_file: Option<PathBuf>,
    muted_by_deck_audio: bool,
    last_paused: Option<bool>,
    last_speed: f32,
    last_sync_at: Instant,
    mpv_binary: Option<PathBuf>,
}

impl FloatingVideoPlayer {
    pub fn new() -> Self {
        let pid = std::process::id();
        #[cfg(target_os = "windows")]
        let ipc_path = format!(r"\\.\pipe\rustdj-mpv-{pid}");
        #[cfg(not(target_os = "windows"))]
        let ipc_path = std::env::temp_dir()
            .join(format!("rustdj-mpv-{pid}.sock"))
            .to_string_lossy()
            .to_string();

        let mpv_binary = find_mpv_binary();
        Self {
            child: None,
            ipc_path,
            active_deck: None,
            active_file: None,
            muted_by_deck_audio: true,
            last_paused: None,
            last_speed: 1.0,
            last_sync_at: Instant::now(),
            mpv_binary,
        }
    }

    pub fn active_deck(&self) -> Option<DeckId> {
        self.active_deck
    }

    pub fn is_open(&mut self) -> bool {
        if let Some(child) = &mut self.child {
            match child.try_wait() {
                Ok(None) => true,
                _ => {
                    self.child = None;
                    self.active_deck = None;
                    self.active_file = None;
                    false
                }
            }
        } else {
            false
        }
    }

    pub fn open_for_deck(
        &mut self,
        deck: DeckId,
        path: &Path,
        mute_mpv_audio: bool,
        start_paused: bool,
    ) -> Result<(), String> {
        if self.mpv_binary.is_none() {
            self.mpv_binary = find_mpv_binary();
        }
        let Some(mpv_exe) = self.mpv_binary.clone() else {
            return Err(
                "Player de vídeo 'mpv' não encontrado. Use o instalador RustDJ-Setup.exe ou coloque mpv.exe na pasta do RustDJ."
                    .to_string(),
            );
        };

        // Restart cleanly when switching audio ownership mode or if mpv isn't running
        if !self.is_open() || self.muted_by_deck_audio != mute_mpv_audio {
            self.close();
            self.spawn_mpv(&mpv_exe, path, mute_mpv_audio, start_paused)?;
        } else {
            let path_str = path.to_string_lossy().to_string();
            let cmd = serde_json::json!({
                "command": ["loadfile", path_str, "replace"]
            });
            if !self.send_ipc(&cmd.to_string()) {
                self.close();
                self.spawn_mpv(&mpv_exe, path, mute_mpv_audio, start_paused)?;
            } else {
                self.send_pause(start_paused);
            }
        }

        self.active_deck = Some(deck);
        self.active_file = Some(path.to_path_buf());
        self.muted_by_deck_audio = mute_mpv_audio;
        self.last_paused = Some(start_paused);
        self.last_speed = 1.0;
        self.last_sync_at = Instant::now();
        Ok(())
    }

    fn spawn_mpv(
        &mut self,
        mpv_exe: &Path,
        path: &Path,
        mute_mpv_audio: bool,
        start_paused: bool,
    ) -> Result<(), String> {
        #[cfg(not(target_os = "windows"))]
        let _ = std::fs::remove_file(&self.ipc_path);

        let mut cmd = Command::new(mpv_exe);
        cmd.arg("--ontop")
            .arg("--keep-open=yes")
            .arg("--hwdec=auto-safe")
            .arg("--force-window=yes")
            .arg("--geometry=480x270+40+40")
            .arg("--title=RustDJ Vídeo (Duplo clique = Tela Cheia)")
            .arg(format!("--input-ipc-server={}", self.ipc_path))
            .arg("--osc=yes")
            .arg("--osd-level=1");

        if mute_mpv_audio {
            cmd.arg("--audio=no");
        }
        if start_paused {
            cmd.arg("--pause=yes");
        }
        cmd.arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(target_os = "windows")]
        {
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("Falha ao abrir janela de vídeo (mpv): {e}"))?;
        self.child = Some(child);
        Ok(())
    }

    pub fn sync_deck(&mut self, deck: DeckId, playing: bool, pos_secs: f64, speed: f32) {
        if self.active_deck != Some(deck) || !self.is_open() {
            return;
        }
        let paused = !playing;
        if self.last_paused != Some(paused) {
            if self.send_pause(paused) {
                self.last_paused = Some(paused);
            }
            if playing && self.muted_by_deck_audio {
                let _ = self.send_seek(pos_secs);
            }
        }
        if (speed - self.last_speed).abs() > 0.005
            && self.last_sync_at.elapsed().as_millis() >= 120
        {
            let cmd = serde_json::json!({
                "command": ["set_property", "speed", speed as f64]
            });
            if self.send_ipc(&cmd.to_string()) {
                self.last_speed = speed;
                self.last_sync_at = Instant::now();
            }
        }
    }

    pub fn seek_deck(&mut self, deck: DeckId, pos_secs: f64) {
        if self.active_deck != Some(deck) || !self.is_open() {
            return;
        }
        let _ = self.send_seek(pos_secs);
    }

    pub fn stop_deck(&mut self, deck: DeckId) {
        if self.active_deck != Some(deck) || !self.is_open() {
            return;
        }
        if self.send_pause(true) {
            self.last_paused = Some(true);
        }
        let _ = self.send_seek(0.0);
    }

    fn send_pause(&self, paused: bool) -> bool {
        let cmd = serde_json::json!({
            "command": ["set_property", "pause", paused]
        });
        self.send_ipc(&cmd.to_string())
    }

    fn send_seek(&self, pos_secs: f64) -> bool {
        let cmd = serde_json::json!({
            "command": ["seek", pos_secs.max(0.0), "absolute", "exact"]
        });
        self.send_ipc(&cmd.to_string())
    }

    #[cfg(target_os = "windows")]
    fn send_ipc(&self, json_line: &str) -> bool {
        use std::fs::OpenOptions;
        if let Ok(mut pipe) = OpenOptions::new().write(true).open(&self.ipc_path) {
            let ok = writeln!(pipe, "{json_line}").is_ok() && pipe.flush().is_ok();
            return ok;
        }
        false
    }

    #[cfg(not(target_os = "windows"))]
    fn send_ipc(&self, json_line: &str) -> bool {
        use std::os::unix::net::UnixStream;
        if let Ok(mut stream) = UnixStream::connect(&self.ipc_path) {
            let ok = writeln!(stream, "{json_line}").is_ok() && stream.flush().is_ok();
            return ok;
        }
        false
    }

    pub fn close(&mut self) {
        if self.child.is_some() {
            let _ = self.send_ipc(r#"{"command":["quit"]}"#);
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.active_deck = None;
        self.active_file = None;
        self.last_paused = None;
        #[cfg(not(target_os = "windows"))]
        let _ = std::fs::remove_file(&self.ipc_path);
    }
}

impl Drop for FloatingVideoPlayer {
    fn drop(&mut self) {
        self.close();
    }
}

/// Independent compact video preview window (mpv) so the operator can audition
/// video playbacks/clips from the library without interrupting the on-air video.
pub struct VideoPreviewPlayer {
    child: Option<Child>,
    ipc_path: String,
    active_file: Option<PathBuf>,
    mpv_binary: Option<PathBuf>,
}

impl VideoPreviewPlayer {
    pub fn new() -> Self {
        let pid = std::process::id();
        #[cfg(target_os = "windows")]
        let ipc_path = format!(r"\\.\pipe\stageplay-mpv-preview-{pid}");
        #[cfg(not(target_os = "windows"))]
        let ipc_path = std::env::temp_dir()
            .join(format!("stageplay-mpv-preview-{pid}.sock"))
            .to_string_lossy()
            .to_string();

        Self {
            child: None,
            ipc_path,
            active_file: None,
            mpv_binary: find_mpv_binary(),
        }
    }

    pub fn is_open(&mut self) -> bool {
        if let Some(child) = &mut self.child {
            match child.try_wait() {
                Ok(None) => true,
                _ => {
                    self.child = None;
                    self.active_file = None;
                    false
                }
            }
        } else {
            false
        }
    }

    pub fn active_file(&self) -> Option<&Path> {
        self.active_file.as_deref()
    }

    pub fn preview_file(&mut self, path: &Path, mute_audio: bool) -> Result<(), String> {
        if self.mpv_binary.is_none() {
            self.mpv_binary = find_mpv_binary();
        }
        let Some(mpv_exe) = self.mpv_binary.clone() else {
            return Err(
                "Player de vídeo 'mpv' não encontrado para Preview de Vídeo. Coloque mpv.exe na pasta do app."
                    .to_string(),
            );
        };

        if !self.is_open() {
            self.spawn_preview(&mpv_exe, path, mute_audio)?;
        } else {
            let path_str = path.to_string_lossy().to_string();
            let cmd = serde_json::json!({
                "command": ["loadfile", path_str, "replace"]
            });
            if !self.send_ipc(&cmd.to_string()) {
                self.close();
                self.spawn_preview(&mpv_exe, path, mute_audio)?;
            } else {
                let _ = self.send_ipc(r#"{"command":["set_property","pause",false]}"#);
            }
        }
        self.active_file = Some(path.to_path_buf());
        Ok(())
    }

    fn spawn_preview(
        &mut self,
        mpv_exe: &Path,
        path: &Path,
        mute_audio: bool,
    ) -> Result<(), String> {
        #[cfg(not(target_os = "windows"))]
        let _ = std::fs::remove_file(&self.ipc_path);

        let mut cmd = Command::new(mpv_exe);
        cmd.arg("--ontop")
            .arg("--keep-open=yes")
            .arg("--hwdec=auto-safe")
            .arg("--force-window=yes")
            .arg("--geometry=400x225-24-56")
            .arg("--title=StagePlay — Preview de Vídeo")
            .arg(format!("--input-ipc-server={}", self.ipc_path))
            .arg("--osc=yes")
            .arg("--osd-level=1");

        if mute_audio {
            cmd.arg("--audio=no");
        }

        cmd.arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(target_os = "windows")]
        {
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("Falha ao abrir Preview de Vídeo (mpv): {e}"))?;
        self.child = Some(child);
        Ok(())
    }

    #[cfg(target_os = "windows")]
    fn send_ipc(&self, json_line: &str) -> bool {
        use std::fs::OpenOptions;
        if let Ok(mut pipe) = OpenOptions::new().write(true).open(&self.ipc_path) {
            return writeln!(pipe, "{json_line}").is_ok() && pipe.flush().is_ok();
        }
        false
    }

    #[cfg(not(target_os = "windows"))]
    fn send_ipc(&self, json_line: &str) -> bool {
        use std::os::unix::net::UnixStream;
        if let Ok(mut stream) = UnixStream::connect(&self.ipc_path) {
            return writeln!(stream, "{json_line}").is_ok() && stream.flush().is_ok();
        }
        false
    }

    pub fn close(&mut self) {
        if self.child.is_some() {
            let _ = self.send_ipc(r#"{"command":["quit"]}"#);
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.active_file = None;
        #[cfg(not(target_os = "windows"))]
        let _ = std::fs::remove_file(&self.ipc_path);
    }
}

impl Drop for VideoPreviewPlayer {
    fn drop(&mut self) {
        self.close();
    }
}

pub fn find_mpv_binary() -> Option<PathBuf> {
    let exe_name = if cfg!(target_os = "windows") {
        "mpv.exe"
    } else {
        "mpv"
    };

    if let Ok(current_exe) = std::env::current_exe()
        && let Some(dir) = current_exe.parent()
    {
        for candidate in [
            dir.join("mpv").join(exe_name),
            dir.join(exe_name),
            dir.join("video").join(exe_name),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for p in std::env::split_paths(&path_var) {
            let candidate = p.join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}
