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
    last_ipc_retry_at: Option<Instant>,
    mpv_binary: Option<PathBuf>,
}

/// Builds the mpv CLI arguments for a clean borderless video screen ("só a tela",
/// no window header/titlebar, no OSC toolbar, no OSD overlays) with minimal cold-start latency.
pub fn build_mpv_args(
    ipc_path: &str,
    path: &Path,
    mute_mpv_audio: bool,
    start_paused: bool,
) -> Vec<String> {
    let mut args = vec![
        // Clean video-only screen: no titlebar/header, no borders, no OSC hover bar, no OSD text
        "--no-border".to_string(),
        "--no-osc".to_string(),
        "--osd-level=0".to_string(),
        "--no-osd-bar".to_string(),
        "--window-dragging=yes".to_string(),
        "--ontop".to_string(),
        "--keep-open=yes".to_string(),
        "--idle=yes".to_string(),
        "--force-window=yes".to_string(),
        "--geometry=480x270+40+40".to_string(),
        // Fast startup optimizations: skip user configs, Lua scripts, subtitle scanning, cover art
        "--no-config".to_string(),
        "--load-scripts=no".to_string(),
        "--no-ytdl".to_string(),
        "--sub-auto=no".to_string(),
        "--sid=no".to_string(),
        "--audio-display=no".to_string(),
        "--hwdec=auto-safe".to_string(),
        "--vd-lavc-fast".to_string(),
        "--demuxer-readahead-secs=2".to_string(),
        format!("--input-ipc-server={ipc_path}"),
    ];

    if mute_mpv_audio {
        args.push("--mute=yes".to_string());
    }
    if start_paused {
        args.push("--pause=yes".to_string());
    }
    args.push(path.to_string_lossy().to_string());
    args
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
            last_ipc_retry_at: None,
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

        // Fast path: reuse existing borderless mpv window via a single batched IPC write.
        // Preserves user window position / fullscreen on secondary display and switches in < 50ms.
        let mut reused = false;
        if self.is_open() {
            let path_str = path.to_string_lossy().to_string();
            let batch = [
                serde_json::json!({ "command": ["set_property", "pause", start_paused] })
                    .to_string(),
                serde_json::json!({ "command": ["set_property", "mute", mute_mpv_audio] })
                    .to_string(),
                serde_json::json!({ "command": ["set_property", "speed", 1.0_f64] }).to_string(),
                serde_json::json!({ "command": ["loadfile", path_str, "replace"] }).to_string(),
            ];
            if self.send_ipc_batch(&batch) {
                reused = true;
            }
        }

        if !reused {
            self.close();
            self.spawn_mpv(&mpv_exe, path, mute_mpv_audio, start_paused)?;
        }

        self.active_deck = Some(deck);
        self.active_file = Some(path.to_path_buf());
        self.muted_by_deck_audio = mute_mpv_audio;
        self.last_paused = Some(start_paused);
        self.last_speed = 1.0;
        self.last_sync_at = Instant::now();
        self.last_ipc_retry_at = None;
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
        for arg in build_mpv_args(&self.ipc_path, path, mute_mpv_audio, start_paused) {
            cmd.arg(arg);
        }
        cmd.stdin(Stdio::null())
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
            if let Some(last_retry) = self.last_ipc_retry_at
                && last_retry.elapsed().as_millis() < 35
            {
                return;
            }
            let ok = if playing && self.muted_by_deck_audio {
                let batch = [
                    serde_json::json!({ "command": ["seek", pos_secs.max(0.0), "absolute", "exact"] })
                        .to_string(),
                    serde_json::json!({ "command": ["set_property", "pause", false] }).to_string(),
                ];
                self.send_ipc_batch(&batch)
            } else {
                self.send_pause(paused)
            };
            if ok {
                self.last_paused = Some(paused);
                self.last_ipc_retry_at = None;
            } else {
                self.last_ipc_retry_at = Some(Instant::now());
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
        let batch = [
            serde_json::json!({ "command": ["set_property", "pause", true] }).to_string(),
            serde_json::json!({ "command": ["seek", 0.0_f64, "absolute", "exact"] }).to_string(),
        ];
        if self.send_ipc_batch(&batch) {
            self.last_paused = Some(true);
        }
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

    fn send_ipc(&self, json_line: &str) -> bool {
        self.send_ipc_batch(&[json_line.to_string()])
    }

    #[cfg(target_os = "windows")]
    fn send_ipc_batch(&self, json_lines: &[String]) -> bool {
        use std::fs::OpenOptions;
        if let Ok(mut pipe) = OpenOptions::new().write(true).open(&self.ipc_path) {
            let mut payload = String::new();
            for line in json_lines {
                payload.push_str(line);
                payload.push('\n');
            }
            return pipe.write_all(payload.as_bytes()).is_ok() && pipe.flush().is_ok();
        }
        false
    }

    #[cfg(not(target_os = "windows"))]
    fn send_ipc_batch(&self, json_lines: &[String]) -> bool {
        use std::os::unix::net::UnixStream;
        if let Ok(mut stream) = UnixStream::connect(&self.ipc_path) {
            let mut payload = String::new();
            for line in json_lines {
                payload.push_str(line);
                payload.push('\n');
            }
            return stream.write_all(payload.as_bytes()).is_ok() && stream.flush().is_ok();
        }
        false
    }

    pub fn close(&mut self) {
        if self.child.is_some() {
            let _ = self.send_ipc(r#"{"command":["quit"]}"#);
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            // Reap process off the UI thread so closing video never stutters the interface
            let _ = std::thread::Builder::new()
                .name("rustdj-mpv-reap".to_string())
                .spawn(move || {
                    let _ = child.wait();
                });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mpv_args_borderless_no_header_and_fast_load() {
        let args = build_mpv_args(
            r"\\.\pipe\rustdj-test",
            Path::new("C:\\Videos\\clip.mp4"),
            false,
            true,
        );
        assert!(args.iter().any(|a| a == "--no-border"));
        assert!(args.iter().any(|a| a == "--no-osc"));
        assert!(args.iter().any(|a| a == "--osd-level=0"));
        assert!(args.iter().any(|a| a == "--no-osd-bar"));
        assert!(args.iter().any(|a| a == "--window-dragging=yes"));
        assert!(args.iter().any(|a| a == "--no-config"));
        assert!(args.iter().any(|a| a == "--load-scripts=no"));
        assert!(args.iter().any(|a| a == "--sub-auto=no"));
        assert!(args.iter().any(|a| a == "--pause=yes"));
        assert!(!args.iter().any(|a| a == "--osc=yes"));
        assert!(!args.iter().any(|a| a.starts_with("--title=")));
        assert!(!args.iter().any(|a| a == "--mute=yes"));
        assert_eq!(args.last().map(String::as_str), Some("C:\\Videos\\clip.mp4"));
    }
}

