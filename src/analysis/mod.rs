use crate::audio::decode::{TrackAudio, decode_for_fast_analysis, extract_mono_window_for_bpm};
use crate::audio::dsp::compute_integrated_lufs;
use crate::library::db::LibraryDb;
use crate::library::is_supported_video_ext;
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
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

pub struct AnalysisWorker {
    job_tx: Sender<AnalysisJob>,
    pub result_rx: Receiver<AnalysisResult>,
    pending: Arc<AtomicUsize>,
    paused: Arc<AtomicBool>,
}

impl AnalysisWorker {
    pub fn start(db_path: PathBuf) -> Self {
        let (job_tx, job_rx) = unbounded::<AnalysisJob>();
        let (result_tx, result_rx) = unbounded::<AnalysisResult>();
        let pending = Arc::new(AtomicUsize::new(0));
        let paused = Arc::new(AtomicBool::new(false));
        let seen_this_run: Arc<Mutex<HashSet<i64>>> = Arc::new(Mutex::new(HashSet::new()));

        // 1 polite background worker: keeps Core i3 CPU & disk free for instant deck loading
        let rx = job_rx;
        let tx = result_tx;
        let pending_bg = Arc::clone(&pending);
        let paused_bg = Arc::clone(&paused);
        let seen_bg = Arc::clone(&seen_this_run);
        let db_p = db_path;

        std::thread::Builder::new()
            .name("rustdj-analyzer".to_string())
            .spawn(move || {
                let db = match LibraryDb::open(&db_p) {
                    Ok(db) => db,
                    Err(err) => {
                        log::error!("Analyzer falhou ao abrir SQLite: {err}");
                        return;
                    }
                };

                while let Ok(job) = rx.recv() {
                    // Yield CPU & disk immediately whenever a deck is loading a track
                    while paused_bg.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(40));
                    }

                    // Never demux huge video files in the background BPM analyzer
                    if job.predecoded.is_none() && is_supported_video_ext(Path::new(&job.path)) {
                        pending_bg.fetch_sub(1, Ordering::Relaxed);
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
                        {
                            pending_bg.fetch_sub(1, Ordering::Relaxed);
                            continue;
                        }
                    }

                    if let Some(audio) = job.predecoded {
                        let (mono, sr) = extract_mono_window_for_bpm(&audio, 32.0);
                        let bpm = analyze_samples_bpm(&mono, sr);
                        let lufs = compute_integrated_lufs(&audio.samples_i16, audio.sample_rate);
                        let _ = db.update_track_analysis(
                            job.track_id,
                            bpm,
                            &audio.waveform_peaks,
                            Some(audio.duration_secs),
                        );
                        if let Some(lufs_val) = lufs {
                            let _ = db.update_track_lufs(job.track_id, lufs_val);
                        }
                        let _ = tx.send(AnalysisResult {
                            track_id: job.track_id,
                            bpm,
                            peaks: audio.waveform_peaks.clone(),
                            duration_secs: audio.duration_secs,
                            lufs_integrated: lufs,
                        });
                    } else {
                        match decode_for_fast_analysis(Path::new(&job.path)) {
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
                                let _ = tx.send(AnalysisResult {
                                    track_id: job.track_id,
                                    bpm,
                                    peaks: fast.waveform_peaks,
                                    duration_secs: fast.duration_secs,
                                    lufs_integrated: None,
                                });
                            }
                            Err(err) => {
                                log::warn!(
                                    "Falha ao decodificar {:?} para análise: {err}",
                                    job.path
                                );
                            }
                        }
                        // Brief polite breath between background files so UI & disk stay snappy
                        std::thread::sleep(Duration::from_millis(20));
                    }

                    pending_bg.fetch_sub(1, Ordering::Relaxed);
                }
            })
            .expect("Falha ao iniciar thread de análise BPM");

        Self {
            job_tx,
            result_rx,
            pending,
            paused,
        }
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
    }

    pub fn enqueue(&self, track_id: i64, path: String, force: bool) {
        self.pending.fetch_add(1, Ordering::Relaxed);
        if self
            .job_tx
            .send(AnalysisJob {
                track_id,
                path,
                force,
                predecoded: None,
            })
            .is_err()
        {
            self.pending.fetch_sub(1, Ordering::Relaxed);
        }
    }

    pub fn enqueue_with_audio(&self, track_id: i64, path: String, audio: Arc<TrackAudio>) {
        self.pending.fetch_add(1, Ordering::Relaxed);
        if self
            .job_tx
            .send(AnalysisJob {
                track_id,
                path,
                force: true,
                predecoded: Some(audio),
            })
            .is_err()
        {
            self.pending.fetch_sub(1, Ordering::Relaxed);
        }
    }

    pub fn enqueue_batch(&self, items: Vec<(i64, String)>) {
        for (id, path) in items {
            self.enqueue(id, path, false);
        }
    }

    pub fn pending_count(&self) -> usize {
        self.pending.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_bpm_128() {
        let sr = 44_100u32;
        let secs = 16usize;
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

        let detected = analyze_samples_bpm(&mono, sr).expect("BPM deveria ser detectado");
        assert!(
            (detected - 128.0).abs() <= 1.5,
            "Esperado ~128 BPM, detectado {detected}"
        );
    }
}
