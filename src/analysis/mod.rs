use crate::audio::decode::{
    TrackAudio, decode_for_fast_analysis_with_pause, extract_mono_window_for_bpm,
};
use crate::audio::dsp::compute_integrated_lufs;
use crate::library::db::LibraryDb;
use crate::library::is_supported_video_ext;
use crossbeam_channel::{Receiver, unbounded};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct AnalysisResult {
    pub track_id: i64,
    pub bpm: Option<f64>,
    pub peaks: Vec<u8>,
    pub duration_secs: f64,
    pub lufs_integrated: Option<f32>,
}

#[derive(Clone, Debug)]
pub struct AnalysisJob {
    pub track_id: i64,
    pub path: String,
    pub force: bool,
    pub predecoded: Option<Arc<TrackAudio>>,
}

pub fn normalize_dj_bpm(raw: f64) -> Option<f64> {
    if !raw.is_finite() || raw <= 0.0 {
        return None;
    }
    let mut bpm = raw;
    while bpm < 60.0 {
        bpm *= 2.0;
    }
    while bpm > 195.0 {
        bpm *= 0.5;
    }
    Some((bpm * 10.0).round() / 10.0)
}

pub fn analyze_samples_bpm(mono: &[f32], sample_rate: u32) -> Option<f64> {
    if mono.len() < (sample_rate as usize) * 4 {
        return None;
    }
    let raw = timestretch_analysis::detect_bpm(mono, sample_rate);
    normalize_dj_bpm(raw)
}

struct QueueState {
    urgent: VecDeque<AnalysisJob>,
    normal: VecDeque<AnalysisJob>,
    urgent_ids: HashSet<i64>,
    normal_ids: HashSet<i64>,
    deck_loading: bool,
    any_deck_playing: bool,
    shutdown: bool,
}

impl QueueState {
    fn new() -> Self {
        Self {
            urgent: VecDeque::new(),
            normal: VecDeque::new(),
            urgent_ids: HashSet::new(),
            normal_ids: HashSet::new(),
            deck_loading: false,
            any_deck_playing: false,
            shutdown: false,
        }
    }

    /// Pops the next eligible job for `worker_idx`:
    /// - Returns `None` if a deck is actively decoding (`deck_loading`).
    /// - `worker_idx == 0` is the dedicated urgent lane: it ONLY runs `urgent` jobs so it can
    ///   never get stuck paused mid-file on a background batch track when the user hits Play.
    /// - `worker_idx > 0` runs `urgent` then `normal` batch jobs when both decks are stopped,
    ///   and sleeps at 0% CPU while any deck is playing.
    fn pop_next_for_worker(&mut self, worker_idx: usize) -> Option<(AnalysisJob, bool)> {
        if self.deck_loading {
            return None;
        }
        if worker_idx == 0 {
            if let Some(job) = self.urgent.pop_front() {
                self.urgent_ids.remove(&job.track_id);
                return Some((job, true));
            }
            return None;
        }
        if self.any_deck_playing {
            return None;
        }

        if let Some(job) = self.urgent.pop_front() {
            self.urgent_ids.remove(&job.track_id);
            return Some((job, true));
        }
        if let Some(job) = self.normal.pop_front() {
            self.normal_ids.remove(&job.track_id);
            return Some((job, false));
        }
        None
    }
}

pub struct AnalysisWorker {
    queue: Arc<(Mutex<QueueState>, Condvar)>,
    pub result_rx: Receiver<AnalysisResult>,
    pending: Arc<AtomicUsize>,
    seen_this_run: Arc<Mutex<HashSet<i64>>>,
    /// True while a deck is actively decoding a track (shared with folder scanner & watcher).
    deck_loading: Arc<AtomicBool>,
    /// True while either a deck is loading OR any deck is playing (pauses batch decode mid-file).
    batch_paused: Arc<AtomicBool>,
}

impl AnalysisWorker {
    pub fn start(db_path: PathBuf) -> Self {
        let (result_tx, result_rx) = unbounded::<AnalysisResult>();
        let queue = Arc::new((Mutex::new(QueueState::new()), Condvar::new()));
        let pending = Arc::new(AtomicUsize::new(0));
        let deck_loading = Arc::new(AtomicBool::new(false));
        let batch_paused = Arc::new(AtomicBool::new(false));
        let seen_this_run: Arc<Mutex<HashSet<i64>>> = Arc::new(Mutex::new(HashSet::new()));

        // Worker #0 is dedicated exclusively to urgent (loaded/selected) tracks so it responds
        // instantaneously even when a deck is playing and batch workers are paused mid-file.
        // Workers #1..=batch_workers run in parallel (2 on Core i3, up to 3 on larger CPUs)
        // when both decks are stopped and sleep on the Condvar (0% CPU) while playing.
        let batch_workers = std::thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(2, 3))
            .unwrap_or(2);
        let worker_count = 1 + batch_workers;

        for worker_idx in 0..worker_count {
            let q = Arc::clone(&queue);
            let tx = result_tx.clone();
            let pending_bg = Arc::clone(&pending);
            let deck_loading_bg = Arc::clone(&deck_loading);
            let batch_paused_bg = Arc::clone(&batch_paused);
            let seen_bg = Arc::clone(&seen_this_run);
            let db_p = db_path.clone();

            std::thread::Builder::new()
                .name(format!("rustdj-analyzer-{worker_idx}"))
                .spawn(move || {
                    let db = match LibraryDb::open(&db_p) {
                        Ok(db) => db,
                        Err(err) => {
                            log::error!("Analyzer-{worker_idx} falhou ao abrir SQLite: {err}");
                            return;
                        }
                    };

                    loop {
                        let (job, is_urgent) = {
                            let (lock, cvar) = &*q;
                            let mut state = match lock.lock() {
                                Ok(g) => g,
                                Err(_) => break,
                            };
                            loop {
                                if state.shutdown {
                                    return;
                                }
                                if let Some(item) = state.pop_next_for_worker(worker_idx) {
                                    break item;
                                }
                                state = match cvar.wait(state) {
                                    Ok(g) => g,
                                    Err(_) => return,
                                };
                            }
                        };

                        // Skip huge video files during background batch sweeps, but DO allow
                        // urgent jobs (a video explicitly loaded into a deck) so its waveform
                        // and BPM are extracted immediately and cached in SQLite.
                        if !is_urgent
                            && job.predecoded.is_none()
                            && is_supported_video_ext(Path::new(&job.path))
                        {
                            let _ = pending_bg.fetch_update(
                                Ordering::Relaxed,
                                Ordering::Relaxed,
                                |v| Some(v.saturating_sub(1)),
                            );
                            continue;
                        }

                        if !job.force {
                            let newly_inserted = seen_bg
                                .lock()
                                .map(|mut s| s.insert(job.track_id))
                                .unwrap_or(true);
                            if !newly_inserted {
                                pending_bg.fetch_sub(1, Ordering::Relaxed);
                                continue;
                            }
                            if let Ok(Some(existing)) = db.get_track(job.track_id)
                                && existing.bpm.is_some()
                                && !existing.waveform_peaks.is_empty()
                                && existing.lufs_integrated.is_some()
                            {
                                pending_bg.fetch_sub(1, Ordering::Relaxed);
                                continue;
                            }
                        }

                        if let Some(audio) = job.predecoded {
                            let (mono, sr) = extract_mono_window_for_bpm(&audio, 32.0);
                            let bpm = analyze_samples_bpm(&mono, sr);
                            let lufs = compute_integrated_lufs(&audio.pcm_i16, audio.sample_rate);
                            let _ = db.update_track_analysis(
                                job.track_id,
                                bpm,
                                &audio.waveform_peaks,
                                Some(audio.duration_secs),
                            );
                            if let Some(v) = lufs {
                                let _ = db.update_track_lufs(job.track_id, v);
                            }
                            let _ = tx.send(AnalysisResult {
                                track_id: job.track_id,
                                bpm,
                                peaks: audio.waveform_peaks.clone(),
                                duration_secs: audio.duration_secs,
                                lufs_integrated: lufs,
                            });
                        } else {
                            // Batch jobs yield immediately if a deck loads OR starts playing;
                            // urgent jobs only yield while a deck is actively decoding.
                            let pause_ref = if is_urgent {
                                deck_loading_bg.as_ref()
                            } else {
                                batch_paused_bg.as_ref()
                            };
                            match decode_for_fast_analysis_with_pause(
                                Path::new(&job.path),
                                Some(pause_ref),
                            ) {
                                Ok(fast) => {
                                    let bpm =
                                        analyze_samples_bpm(&fast.mono_window, fast.sample_rate);
                                    if let Err(err) = db.update_track_analysis(
                                        job.track_id,
                                        bpm,
                                        &fast.waveform_peaks,
                                        Some(fast.duration_secs),
                                    ) {
                                        log::warn!(
                                            "Falha ao gravar análise da faixa {}: {err}",
                                            job.track_id
                                        );
                                    }
                                    if let Some(v) = fast.lufs_integrated {
                                        let _ = db.update_track_lufs(job.track_id, v);
                                    }
                                    let _ = tx.send(AnalysisResult {
                                        track_id: job.track_id,
                                        bpm,
                                        peaks: fast.waveform_peaks,
                                        duration_secs: fast.duration_secs,
                                        lufs_integrated: fast.lufs_integrated,
                                    });
                                }
                                Err(err) => {
                                    if Path::new(&job.path).is_file() {
                                        let _ = db.mark_bpm_analysis_failed(job.track_id);
                                    }
                                    log::warn!(
                                        "Falha ao decodificar {:?} para BPM: {err}",
                                        job.path
                                    );
                                }
                            }
                            if !is_urgent {
                                // Brief polite breath between batch files so UI & disk stay snappy
                                std::thread::sleep(Duration::from_millis(12));
                            }
                        }

                        let _ = pending_bg.fetch_update(
                            Ordering::Relaxed,
                            Ordering::Relaxed,
                            |v| Some(v.saturating_sub(1)),
                        );
                    }
                })
                .expect("Falha ao iniciar thread de análise BPM");
        }

        Self {
            queue,
            result_rx,
            pending,
            seen_this_run,
            deck_loading,
            batch_paused,
        }
    }

    /// Updates live deck loading & playback states so batch BPM analysis pauses
    /// whenever any deck is playing and resumes with multiple workers when both decks are stopped.
    pub fn set_playback_state(&self, deck_loading: bool, any_deck_playing: bool) {
        self.deck_loading.store(deck_loading, Ordering::Release);
        self.batch_paused
            .store(deck_loading || any_deck_playing, Ordering::Release);

        let (lock, cvar) = &*self.queue;
        if let Ok(mut state) = lock.lock()
            && (state.deck_loading != deck_loading || state.any_deck_playing != any_deck_playing)
        {
            state.deck_loading = deck_loading;
            state.any_deck_playing = any_deck_playing;
            cvar.notify_all();
        }
    }

    pub fn set_paused(&self, paused: bool) {
        let playing = {
            let (lock, _) = &*self.queue;
            lock.lock().map(|s| s.any_deck_playing).unwrap_or(false)
        };
        self.set_playback_state(paused, playing);
    }

    pub fn paused_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.deck_loading)
    }

    #[allow(dead_code)]
    pub fn enqueue(&self, track_id: i64, path: String, force: bool) {
        let (lock, cvar) = &*self.queue;
        if let Ok(mut state) = lock.lock() {
            if !force && (state.normal_ids.contains(&track_id) || state.urgent_ids.contains(&track_id)) {
                return;
            }
            state.normal_ids.insert(track_id);
            state.normal.push_back(AnalysisJob {
                track_id,
                path,
                force,
                predecoded: None,
            });
            self.pending.fetch_add(1, Ordering::Relaxed);
            cvar.notify_all();
        }
    }

    /// Promotes a selected/clicked track to the top-priority queue so its BPM is calculated
    /// immediately (even while another deck is playing or a large batch is pending).
    pub fn enqueue_urgent(&self, track_id: i64, path: String, force: bool) {
        let (lock, cvar) = &*self.queue;
        if let Ok(mut state) = lock.lock() {
            if state.urgent_ids.contains(&track_id) {
                return;
            }
            // If already sitting in the batch queue, remove it from there and promote to urgent
            if state.normal_ids.remove(&track_id)
                && let Some(pos) = state.normal.iter().position(|j| j.track_id == track_id)
            {
                state.normal.remove(pos);
                self.pending.fetch_sub(1, Ordering::Relaxed);
            }
            state.urgent_ids.insert(track_id);
            state.urgent.push_back(AnalysisJob {
                track_id,
                path,
                force,
                predecoded: None,
            });
            self.pending.fetch_add(1, Ordering::Relaxed);
            cvar.notify_all();
        }
    }

    /// Pushes an actively loaded deck track (e.g. a video deck needing immediate waveform + BPM)
    /// to the very front of the urgent queue so Worker #0 decodes it right away.
    pub fn enqueue_urgent_front(&self, track_id: i64, path: String, force: bool) {
        let (lock, cvar) = &*self.queue;
        if let Ok(mut state) = lock.lock() {
            if state.normal_ids.remove(&track_id)
                && let Some(pos) = state.normal.iter().position(|j| j.track_id == track_id)
            {
                state.normal.remove(pos);
                let _ = self
                    .pending
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                        Some(v.saturating_sub(1))
                    });
            }
            if state.urgent_ids.contains(&track_id)
                && let Some(pos) = state.urgent.iter().position(|j| j.track_id == track_id)
            {
                state.urgent.remove(pos);
                let _ = self
                    .pending
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                        Some(v.saturating_sub(1))
                    });
            }
            state.urgent_ids.insert(track_id);
            state.urgent.push_front(AnalysisJob {
                track_id,
                path,
                force,
                predecoded: None,
            });
            self.pending.fetch_add(1, Ordering::Relaxed);
            cvar.notify_all();
        }
    }

    /// Pushes a newly loaded deck's predecoded PCM to the very front of the urgent queue.
    pub fn enqueue_with_audio(&self, track_id: i64, path: String, audio: Arc<TrackAudio>) {
        let (lock, cvar) = &*self.queue;
        if let Ok(mut state) = lock.lock() {
            if state.normal_ids.remove(&track_id)
                && let Some(pos) = state.normal.iter().position(|j| j.track_id == track_id)
            {
                state.normal.remove(pos);
                self.pending.fetch_sub(1, Ordering::Relaxed);
            }
            if state.urgent_ids.contains(&track_id)
                && let Some(pos) = state.urgent.iter().position(|j| j.track_id == track_id)
            {
                state.urgent.remove(pos);
                self.pending.fetch_sub(1, Ordering::Relaxed);
            }
            state.urgent_ids.insert(track_id);
            state.urgent.push_front(AnalysisJob {
                track_id,
                path,
                force: true,
                predecoded: Some(audio),
            });
            self.pending.fetch_add(1, Ordering::Relaxed);
            cvar.notify_all();
        }
    }

    pub fn enqueue_batch(&self, items: Vec<(i64, String)>) {
        if items.is_empty() {
            return;
        }
        let (lock, cvar) = &*self.queue;
        if let Ok(mut state) = lock.lock() {
            let mut added = 0usize;
            for (track_id, path) in items {
                if state.normal_ids.contains(&track_id) || state.urgent_ids.contains(&track_id) {
                    continue;
                }
                state.normal_ids.insert(track_id);
                state.normal.push_back(AnalysisJob {
                    track_id,
                    path,
                    force: false,
                    predecoded: None,
                });
                added += 1;
            }
            if added > 0 {
                self.pending.fetch_add(added, Ordering::Relaxed);
                cvar.notify_all();
            }
        }
    }

    pub fn pending_count(&self) -> usize {
        self.pending.load(Ordering::Relaxed)
    }

    pub fn clear_pending(&self) {
        let (lock, _) = &*self.queue;
        if let Ok(mut state) = lock.lock() {
            let dropped = state.urgent.len() + state.normal.len();
            state.urgent.clear();
            state.normal.clear();
            state.urgent_ids.clear();
            state.normal_ids.clear();
            let _ = self
                .pending
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                    Some(v.saturating_sub(dropped))
                });
        }
        if let Ok(mut seen) = self.seen_this_run.lock() {
            seen.clear();
        }
    }
}

impl Drop for AnalysisWorker {
    fn drop(&mut self) {
        self.deck_loading.store(false, Ordering::Release);
        self.batch_paused.store(false, Ordering::Release);
        let (lock, cvar) = &*self.queue;
        if let Ok(mut state) = lock.lock() {
            state.shutdown = true;
            cvar.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synth_kick_128(sr: u32, secs: usize) -> Vec<f32> {
        let total = sr as usize * secs;
        let mut mono = vec![0.0f32; total];
        let beat_interval = (60.0 / 128.0) * sr as f64;
        let decay_samples = (0.08 * sr as f64) as usize;

        let mut beat_idx = 0usize;
        loop {
            let start = (beat_idx as f64 * beat_interval).round() as usize;
            if start >= total {
                break;
            }
            for n in 0..decay_samples {
                if start + n >= total {
                    break;
                }
                let t = n as f64 / sr as f64;
                // Percussive kick sweep (120 Hz -> 50 Hz) with exponential decay
                let env = (-t * 35.0).exp() as f32;
                let freq = 55.0 + 75.0 * (-t * 45.0).exp();
                let s = (std::f64::consts::TAU * freq * t).sin() as f32 * env * 0.9;
                mono[start + n] += s;
            }
            beat_idx += 1;
        }
        mono
    }

    #[test]
    fn test_detect_bpm_128() {
        let sr = 44_100u32;
        let mono = synth_kick_128(sr, 16);
        let detected = analyze_samples_bpm(&mono, sr).expect("BPM deveria ser detectado");
        assert!(
            (detected - 128.0).abs() <= 1.5,
            "Esperado ~128 BPM, detectado {detected}"
        );
    }

    #[test]
    fn test_detect_bpm_128_decimated_11khz() {
        let sr = 44_100u32;
        let full = synth_kick_128(sr, 16);
        // 4x box-filter decimation: 44_100 Hz -> 11_025 Hz
        let decimated: Vec<f32> = full
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| (c[0] + c[1] + c[2] + c[3]) * 0.25)
            .collect();
        let detected =
            analyze_samples_bpm(&decimated, 11_025).expect("BPM decimated deveria ser detectado");
        assert!(
            (detected - 128.0).abs() <= 1.5,
            "Esperado ~128 BPM a 11.025 kHz, detectado {detected}"
        );
    }

    #[test]
    fn test_priority_queue_and_pause_batch_on_play() {
        let mut q = QueueState::new();
        q.normal.push_back(AnalysisJob {
            track_id: 1,
            path: "a.mp3".into(),
            force: false,
            predecoded: None,
        });
        q.normal_ids.insert(1);
        q.urgent.push_back(AnalysisJob {
            track_id: 2,
            path: "b.mp3".into(),
            force: true,
            predecoded: None,
        });
        q.urgent_ids.insert(2);

        // Playing: worker 1 sleeps, worker 0 gets ONLY urgent
        q.any_deck_playing = true;
        assert!(q.pop_next_for_worker(1).is_none());
        let (job, urgent) = q.pop_next_for_worker(0).unwrap();
        assert_eq!(job.track_id, 2);
        assert!(urgent);
        // Batch job #1 remains paused while a deck is playing
        assert!(q.pop_next_for_worker(0).is_none());

        // Stopped: worker 1 wakes up and pops batch job #1
        q.any_deck_playing = false;
        let (job2, urgent2) = q.pop_next_for_worker(1).unwrap();
        assert_eq!(job2.track_id, 1);
        assert!(!urgent2);
    }
}
