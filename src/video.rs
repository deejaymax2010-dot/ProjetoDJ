use crate::audio::deck::DeckId;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[derive(Default)]
struct VideoTelemetry {
    pos_ms: AtomicU64,
    dur_ms: AtomicU64,
    eof: AtomicBool,
}

impl VideoTelemetry {
    fn reset(&self) {
        self.pos_ms.store(0, Ordering::Release);
        self.dur_ms.store(0, Ordering::Release);
        self.eof.store(false, Ordering::Release);
    }

    fn snapshot(&self) -> (f64, f64, bool) {
        let pos = self.pos_ms.load(Ordering::Acquire) as f64 / 1000.0;
        let dur = self.dur_ms.load(Ordering::Acquire) as f64 / 1000.0;
        let eof = self.eof.load(Ordering::Acquire);
        (pos, dur, eof)
    }
}

fn parse_mpv_ipc_line(line: &str, telemetry: &VideoTelemetry) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
        return;
    };
    if let Some(ev) = val.get("event").and_then(|v| v.as_str()) {
        if ev == "property-change" {
            let name = val.get("name").and_then(|v| v.as_str()).unwrap_or("");
            match name {
                "time-pos" => {
                    if let Some(secs) = val.get("data").and_then(|v| v.as_f64())
                        && secs.is_finite()
                        && secs >= 0.0
                    {
                        telemetry
                            .pos_ms
                            .store((secs * 1000.0).round() as u64, Ordering::Release);
                    }
                }
                "duration" => {
                    if let Some(secs) = val.get("data").and_then(|v| v.as_f64())
                        && secs.is_finite()
                        && secs > 0.0
                    {
                        telemetry
                            .dur_ms
                            .store((secs * 1000.0).round() as u64, Ordering::Release);
                    }
                }
                "eof-reached" => {
                    if let Some(eof) = val.get("data").and_then(|v| v.as_bool()) {
                        telemetry.eof.store(eof, Ordering::Release);
                    }
                }
                _ => {}
            }
        }
        return;
    }

    if let Some(req_id) = val.get("request_id").and_then(|v| v.as_u64()) {
        match req_id {
            10 => {
                if let Some(secs) = val.get("data").and_then(|v| v.as_f64())
                    && secs.is_finite()
                    && secs > 0.0
                {
                    telemetry
                        .dur_ms
                        .store((secs * 1000.0).round() as u64, Ordering::Release);
                }
            }
            11 => {
                if let Some(secs) = val.get("data").and_then(|v| v.as_f64())
                    && secs.is_finite()
                    && secs >= 0.0
                {
                    telemetry
                        .pos_ms
                        .store((secs * 1000.0).round() as u64, Ordering::Release);
                }
            }
            _ => {}
        }
    }
}

const MPV_OBSERVE_CMDS: &str = concat!(
    "{\"command\":[\"observe_property\",1,\"time-pos\"]}\n",
    "{\"command\":[\"observe_property\",2,\"duration\"]}\n",
    "{\"command\":[\"observe_property\",3,\"eof-reached\"]}\n",
    "{\"command\":[\"get_property\",\"duration\"],\"request_id\":10}\n",
    "{\"command\":[\"get_property\",\"time-pos\"],\"request_id\":11}\n",
);

fn spawn_ipc_observer(
    ipc_path: String,
    telemetry: Arc<VideoTelemetry>,
    stop: Arc<AtomicBool>,
) {
    let _ = std::thread::Builder::new()
        .name("rustdj-mpv-obs".to_string())
        .spawn(move || {
            #[cfg(target_os = "windows")]
            {
                use std::fs::OpenOptions;
                for _ in 0..200 {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Ok(mut pipe) = OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&ipc_path)
                    {
                        if pipe.write_all(MPV_OBSERVE_CMDS.as_bytes()).is_err()
                            || pipe.flush().is_err()
                        {
                            return;
                        }
                        let mut reader = BufReader::new(pipe);
                        let mut line = String::new();
                        while !stop.load(Ordering::Relaxed) {
                            line.clear();
                            match reader.read_line(&mut line) {
                                Ok(0) | Err(_) => break,
                                Ok(_) => parse_mpv_ipc_line(&line, &telemetry),
                            }
                        }
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(35));
                }
            }

            #[cfg(not(target_os = "windows"))]
            {
                use std::os::unix::net::UnixStream;
                for _ in 0..200 {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Ok(mut stream) = UnixStream::connect(&ipc_path) {
                        if stream.write_all(MPV_OBSERVE_CMDS.as_bytes()).is_err()
                            || stream.flush().is_err()
                        {
                            return;
                        }
                        let mut reader = BufReader::new(stream);
                        let mut line = String::new();
                        while !stop.load(Ordering::Relaxed) {
                            line.clear();
                            match reader.read_line(&mut line) {
                                Ok(0) | Err(_) => break,
                                Ok(_) => parse_mpv_ipc_line(&line, &telemetry),
                            }
                        }
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(35));
                }
            }
        });
}

pub struct FloatingVideoPlayer {
    child: Option<Child>,
    ipc_path: String,
    active_deck: Option<DeckId>,
    active_file: Option<PathBuf>,
    muted_by_deck_audio: bool,
    desired_mute: bool,
    last_paused: Option<bool>,
    last_speed: f32,
    last_sync_at: Instant,
    last_drift_sync_at: Instant,
    last_vol_pct: f32,
    last_ipc_retry_at: Option<Instant>,
    mpv_binary: Option<PathBuf>,
    telemetry: Arc<VideoTelemetry>,
    observer_stop: Option<Arc<AtomicBool>>,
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
            desired_mute: true,
            last_paused: None,
            last_speed: 1.0,
            last_sync_at: Instant::now(),
            last_drift_sync_at: Instant::now(),
            last_vol_pct: 100.0,
            last_ipc_retry_at: None,
            mpv_binary,
            telemetry: Arc::new(VideoTelemetry::default()),
            observer_stop: None,
        }
    }

    pub fn active_deck(&self) -> Option<DeckId> {
        self.active_deck
    }

    /// Returns `(position_secs, duration_secs, eof_reached)` reported live by mpv.
    pub fn playback_time(&self) -> (f64, f64, bool) {
        self.telemetry.snapshot()
    }

    pub fn is_open(&mut self) -> bool {
        if let Some(child) = &mut self.child {
            match child.try_wait() {
                Ok(None) => true,
                _ => {
                    self.child = None;
                    self.active_deck = None;
                    self.active_file = None;
                    if let Some(stop) = self.observer_stop.take() {
                        stop.store(true, Ordering::Relaxed);
                    }
                    self.telemetry.reset();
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
        self.open_for_deck_at(deck, path, mute_mpv_audio, start_paused, 0.0)
    }

    pub fn open_for_deck_at(
        &mut self,
        deck: DeckId,
        path: &Path,
        mute_mpv_audio: bool,
        start_paused: bool,
        start_pos_secs: f64,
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

        self.telemetry.reset();
        let seek_pos = if start_pos_secs.is_finite() && start_pos_secs > 0.05 {
            self.telemetry
                .pos_ms
                .store((start_pos_secs * 1000.0).round() as u64, Ordering::Release);
            Some(start_pos_secs)
        } else {
            None
        };

        // Fast path: reuse existing borderless mpv window via a single batched IPC write.
        // Preserves user window position / fullscreen on secondary display and switches in < 50ms.
        let mut reused = false;
        if self.is_open() {
            let path_str = path.to_string_lossy().to_string();
            let start_cmd = match seek_pos {
                Some(pos) => serde_json::json!({
                    "command": ["set_property", "start", format!("+{pos:.3}")]
                }),
                None => serde_json::json!({
                    "command": ["set_property", "start", "none"]
                }),
            };
            let batch = [
                serde_json::json!({ "command": ["set_property", "pause", start_paused] })
                    .to_string(),
                serde_json::json!({ "command": ["set_property", "mute", mute_mpv_audio] })
                    .to_string(),
                serde_json::json!({ "command": ["set_property", "volume", 100.0_f64] })
                    .to_string(),
                serde_json::json!({ "command": ["set_property", "speed", 1.0_f64] }).to_string(),
                start_cmd.to_string(),
                serde_json::json!({ "command": ["loadfile", path_str, "replace"] }).to_string(),
            ];
            if self.send_ipc_batch(&batch) {
                reused = true;
            }
        }

        if !reused {
            self.close();
            self.spawn_mpv(&mpv_exe, path, mute_mpv_audio, start_paused, seek_pos.unwrap_or(0.0))?;
        }

        self.active_deck = Some(deck);
        self.active_file = Some(path.to_path_buf());
        self.muted_by_deck_audio = mute_mpv_audio;
        self.desired_mute = mute_mpv_audio;
        self.last_paused = Some(start_paused);
        self.last_speed = 1.0;
        self.last_sync_at = Instant::now();
        self.last_drift_sync_at = Instant::now();
        self.last_vol_pct = 100.0;
        self.last_ipc_retry_at = None;
        Ok(())
    }

    pub fn set_deck_mute(&mut self, deck: DeckId, mute: bool) {
        if self.active_deck != Some(deck) || !self.is_open() {
            return;
        }
        self.desired_mute = mute;
        let cmd = serde_json::json!({
            "command": ["set_property", "mute", mute]
        });
        if self.send_ipc(&cmd.to_string()) {
            self.muted_by_deck_audio = mute;
        }
    }

    pub fn set_deck_volume(&mut self, deck: DeckId, vol_linear: f32) {
        if self.active_deck != Some(deck) || self.muted_by_deck_audio || !self.is_open() {
            return;
        }
        let pct = (vol_linear.clamp(0.0, 1.5) * 100.0).round();
        if (pct - self.last_vol_pct).abs() >= 1.5 && self.last_sync_at.elapsed().as_millis() >= 40 {
            let cmd = serde_json::json!({
                "command": ["set_property", "volume", pct as f64]
            });
            if self.send_ipc(&cmd.to_string()) {
                self.last_vol_pct = pct;
                self.last_sync_at = Instant::now();
            }
        }
    }

    fn spawn_mpv(
        &mut self,
        mpv_exe: &Path,
        path: &Path,
        mute_mpv_audio: bool,
        start_paused: bool,
        start_pos_secs: f64,
    ) -> Result<(), String> {
        #[cfg(not(target_os = "windows"))]
        let _ = std::fs::remove_file(&self.ipc_path);

        let mut args = build_mpv_args(&self.ipc_path, path, mute_mpv_audio, start_paused);
        if start_pos_secs.is_finite() && start_pos_secs > 0.05 && !args.is_empty() {
            let insert_idx = args.len() - 1;
            args.insert(insert_idx, format!("--start=+{start_pos_secs:.3}"));
        }

        let mut cmd = Command::new(mpv_exe);
        for arg in args {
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

        if let Some(prev_stop) = self.observer_stop.take() {
            prev_stop.store(true, Ordering::Relaxed);
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.observer_stop = Some(Arc::clone(&stop));
        spawn_ipc_observer(
            self.ipc_path.clone(),
            Arc::clone(&self.telemetry),
            stop,
        );
        Ok(())
    }

    pub fn sync_deck(&mut self, deck: DeckId, playing: bool, pos_secs: f64, speed: f32) {
        if self.active_deck != Some(deck) || !self.is_open() {
            return;
        }
        if self.muted_by_deck_audio != self.desired_mute {
            let cmd = serde_json::json!({
                "command": ["set_property", "mute", self.desired_mute]
            });
            if self.send_ipc(&cmd.to_string()) {
                self.muted_by_deck_audio = self.desired_mute;
            }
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
            } else if playing && self.telemetry.eof.load(Ordering::Acquire) {
                let batch = [
                    serde_json::json!({ "command": ["seek", 0.0_f64, "absolute", "exact"] })
                        .to_string(),
                    serde_json::json!({ "command": ["set_property", "pause", false] }).to_string(),
                ];
                self.telemetry.eof.store(false, Ordering::Release);
                self.send_ipc_batch(&batch)
            } else {
                self.send_pause(paused)
            };
            if ok {
                self.last_paused = Some(paused);
                self.last_ipc_retry_at = None;
                self.last_drift_sync_at = Instant::now();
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
        if self.muted_by_deck_audio
            && playing
            && self.last_paused == Some(false)
            && self.last_drift_sync_at.elapsed() >= Duration::from_millis(1200)
        {
            let (mpv_pos, mpv_dur, _) = self.telemetry.snapshot();
            if mpv_dur > 0.0 && (mpv_pos - pos_secs).abs() > 0.22 {
                let _ = self.send_seek(pos_secs.max(0.0));
                self.last_drift_sync_at = Instant::now();
            }
        }
    }

    pub fn seek_deck(&mut self, deck: DeckId, pos_secs: f64) {
        if self.active_deck != Some(deck) || !self.is_open() {
            return;
        }
        let clamped = pos_secs.max(0.0);
        self.telemetry
            .pos_ms
            .store((clamped * 1000.0).round() as u64, Ordering::Release);
        self.telemetry.eof.store(false, Ordering::Release);
        let _ = self.send_seek(clamped);
    }

    pub fn stop_deck(&mut self, deck: DeckId) {
        if self.active_deck != Some(deck) || !self.is_open() {
            return;
        }
        self.telemetry.pos_ms.store(0, Ordering::Release);
        self.telemetry.eof.store(false, Ordering::Release);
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
        if let Some(stop) = self.observer_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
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
        self.telemetry.reset();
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

    #[test]
    fn test_parse_mpv_ipc_telemetry() {
        let t = VideoTelemetry::default();
        parse_mpv_ipc_line(
            r#"{"event":"property-change","id":2,"name":"duration","data":215.4}"#,
            &t,
        );
        parse_mpv_ipc_line(
            r#"{"event":"property-change","id":1,"name":"time-pos","data":42.75}"#,
            &t,
        );
        parse_mpv_ipc_line(
            r#"{"event":"property-change","id":3,"name":"eof-reached","data":false}"#,
            &t,
        );
        let (pos, dur, eof) = t.snapshot();
        assert!((pos - 42.75).abs() < 0.01);
        assert!((dur - 215.4).abs() < 0.01);
        assert!(!eof);

        parse_mpv_ipc_line(r#"{"data":301.2,"request_id":10,"error":"success"}"#, &t);
        parse_mpv_ipc_line(r#"{"data":10.5,"request_id":11,"error":"success"}"#, &t);
        parse_mpv_ipc_line(
            r#"{"event":"property-change","id":3,"name":"eof-reached","data":true}"#,
            &t,
        );
        let (pos2, dur2, eof2) = t.snapshot();
        assert!((pos2 - 10.5).abs() < 0.01);
        assert!((dur2 - 301.2).abs() < 0.01);
        assert!(eof2);

        t.reset();
        assert_eq!(t.snapshot(), (0.0, 0.0, false));
    }
}

