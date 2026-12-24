use anyhow::{Context, Result};
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

pub const WAVEFORM_BUCKETS: usize = 400;
/// Safe upper bound (~30 min stereo at 48 kHz ≈ 330 MiB of `i16` PCM) to prevent OOM on long mixes.
pub const MAX_DECODED_PCM_SAMPLES: usize = 48_000 * 60 * 30 * 2;

fn validate_pcm_sample_count(samples: usize) -> Result<()> {
    anyhow::ensure!(
        samples <= MAX_DECODED_PCM_SAMPLES,
        "Faixa excede o limite de memória segura (máx. ~30 min em RAM)"
    );
    Ok(())
}

#[derive(Clone, Debug)]
pub struct TrackAudio {
    /// Interleaved stereo PCM in 16-bit signed integer format (halves RAM vs f32).
    pub pcm_i16: Vec<i16>,
    pub sample_rate: u32,
    pub total_frames: u64,
    pub duration_secs: f64,
    pub waveform_peaks: Vec<u8>,
}

impl TrackAudio {
    #[inline]
    pub fn approx_pcm_bytes(&self) -> usize {
        self.pcm_i16.len() * std::mem::size_of::<i16>()
    }
}

#[derive(Clone, Debug)]
pub struct FastAnalysisData {
    pub mono_window: Vec<f32>,
    pub sample_rate: u32,
    pub waveform_peaks: Vec<u8>,
    pub duration_secs: f64,
    pub lufs_integrated: Option<f32>,
}

fn linear_resample_stereo_i16(input: &[i16], src_rate: u32, dst_rate: u32) -> Vec<i16> {
    let src_frames = input.len() / 2;
    if src_frames == 0 || src_rate == dst_rate {
        return input.to_vec();
    }
    let ratio = src_rate as f64 / dst_rate as f64;
    let dst_frames = ((src_frames as f64) * (dst_rate as f64 / src_rate as f64))
        .round()
        .max(1.0) as usize;
    let mut out = Vec::with_capacity(dst_frames * 2);
    for i in 0..dst_frames {
        let pos = i as f64 * ratio;
        let idx0 = (pos.floor() as usize).min(src_frames - 1);
        let idx1 = (idx0 + 1).min(src_frames - 1);
        let frac = (pos - idx0 as f64) as f32;
        let l0 = input[idx0 * 2] as f32;
        let r0 = input[idx0 * 2 + 1] as f32;
        let l1 = input[idx1 * 2] as f32;
        let r1 = input[idx1 * 2 + 1] as f32;
        out.push((l0 + (l1 - l0) * frac).clamp(-32768.0, 32767.0) as i16);
        out.push((r0 + (r1 - r0) * frac).clamp(-32768.0, 32767.0) as i16);
    }
    out
}

pub fn compute_waveform_peaks(pcm_i16: &[i16], buckets: usize) -> Vec<u8> {
    let total_frames = pcm_i16.len() / 2;
    if total_frames == 0 || buckets == 0 {
        return vec![0; buckets];
    }
    let mut peaks = Vec::with_capacity(buckets);
    for b in 0..buckets {
        let start = (b * total_frames) / buckets;
        let end = (((b + 1) * total_frames) / buckets)
            .max(start + 1)
            .min(total_frames);
        let mut max_abs: i32 = 0;
        // Adaptive stride caps work to <= 512 samples per bucket (< 0.2ms even on 1-hour mixes)
        let stride = ((end - start) / 512).max(1);
        let mut frame = start;
        while frame < end {
            let l = (pcm_i16[frame * 2] as i32).abs();
            let r = (pcm_i16[frame * 2 + 1] as i32).abs();
            let m = l.max(r);
            if m > max_abs {
                max_abs = m;
            }
            frame += stride;
        }
        let byte = ((max_abs.min(32767) * 255) / 32767) as u8;
        peaks.push(byte);
    }
    peaks
}

/// Fast single-allocation decode directly into interleaved stereo i16 PCM.
/// Reads non-video files <= 64 MB into RAM in one sequential OS read to eliminate NTFS
/// syscall overhead on Windows, reuses `cached_peaks` when available, and checks
/// `cancel_flag` periodically so rapid deck switching aborts stale decodes immediately.
/// When Symphonia cannot decode a container/codec (e.g. Opus in MP4, MKV, WebM, AVI, AC3),
/// falls back transparently to headless `mpv --ao=pcm`.
pub fn decode_audio_file_cancellable(
    path: &Path,
    cached_peaks: Option<&[u8]>,
    cancel_flag: Option<&AtomicBool>,
) -> Result<TrackAudio> {
    if cancel_flag.is_some_and(|c| c.load(Ordering::Relaxed)) {
        anyhow::bail!("Carregamento cancelado");
    }
    match decode_via_symphonia_cancellable(path, cached_peaks, cancel_flag) {
        Ok(audio) => Ok(audio),
        Err(sym_err) => {
            if cancel_flag.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(sym_err);
            }
            match decode_via_mpv_pcm(path, cached_peaks, cancel_flag) {
                Ok(audio) => Ok(audio),
                Err(mpv_err) => {
                    log::debug!(
                        "Fallback mpv PCM falhou para {:?}: {mpv_err} (erro Symphonia: {sym_err})",
                        path
                    );
                    Err(sym_err)
                }
            }
        }
    }
}

fn decode_via_symphonia_cancellable(
    path: &Path,
    cached_peaks: Option<&[u8]>,
    cancel_flag: Option<&AtomicBool>,
) -> Result<TrackAudio> {
    if cancel_flag.is_some_and(|c| c.load(Ordering::Relaxed)) {
        anyhow::bail!("Carregamento cancelado");
    }

    const IN_MEMORY_READ_LIMIT: u64 = 64 * 1024 * 1024;
    let is_video = crate::library::is_supported_video_ext(path);
    let file_len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(u64::MAX);
    let mss = if !is_video && file_len <= IN_MEMORY_READ_LIMIT {
        let bytes =
            std::fs::read(path).with_context(|| format!("Não foi possível abrir {:?}", path))?;
        MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default())
    } else {
        let file =
            File::open(path).with_context(|| format!("Não foi possível abrir {:?}", path))?;
        MediaSourceStream::new(Box::new(file), Default::default())
    };

    if cancel_flag.is_some_and(|c| c.load(Ordering::Relaxed)) {
        anyhow::bail!("Carregamento cancelado");
    }

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .with_context(|| format!("Formato não suportado para {:?}", path))?;

    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.channels.is_some())
        .or_else(|| {
            format
                .tracks()
                .iter()
                .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        })
        .context("Nenhuma faixa de áudio encontrada")?;

    let track_id = track.id;
    let mut sample_rate = track.codec_params.sample_rate.unwrap_or(44_100);
    let est_samples = track
        .codec_params
        .n_frames
        .map(|n| (n as usize).saturating_mul(2).min(48_000 * 60 * 15 * 2))
        .unwrap_or(44_100 * 240 * 2);

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .context("Codec de áudio não suportado")?;

    let mut pcm_i16: Vec<i16> = Vec::with_capacity(est_samples);
    let mut sample_buf: Option<SampleBuffer<i16>> = None;
    let mut packet_idx: u32 = 0;

    loop {
        if let Some(cancel) = cancel_flag
            && (packet_idx & 15) == 0
            && cancel.load(Ordering::Relaxed)
        {
            anyhow::bail!("Carregamento cancelado");
        }
        packet_idx = packet_idx.wrapping_add(1);

        let packet = match format.next_packet() {
            Ok(pkt) => pkt,
            Err(SymphoniaError::IoError(_)) => break,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(err) => return Err(err.into()),
        };

        if packet.track_id() != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(SymphoniaError::IoError(_)) => break,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(err) => return Err(err.into()),
        };

        let spec = *decoded.spec();
        if spec.rate > 0 {
            sample_rate = spec.rate;
        }
        let ch = spec.channels.count().max(1);
        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }
        validate_pcm_sample_count(pcm_i16.len().saturating_add(frames.saturating_mul(2)))?;

        let buf = sample_buf.get_or_insert_with(|| {
            SampleBuffer::<i16>::new(decoded.capacity() as u64, spec)
        });
        if buf.capacity() < frames * ch {
            *buf = SampleBuffer::<i16>::new(decoded.capacity() as u64, spec);
        }
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();

        match ch {
            2 => {
                pcm_i16.extend_from_slice(samples);
            }
            1 => {
                pcm_i16.reserve(frames * 2);
                for &s in samples {
                    pcm_i16.push(s);
                    pcm_i16.push(s);
                }
            }
            _ => {
                pcm_i16.reserve(frames * 2);
                for frame in samples.chunks_exact(ch) {
                    pcm_i16.push(frame[0]);
                    pcm_i16.push(frame[1]);
                }
            }
        }
    }

    anyhow::ensure!(
        !pcm_i16.is_empty(),
        "Arquivo sem amostras de áudio decodificáveis"
    );

    // timestretch exige taxa entre 32 kHz e 192 kHz
    if sample_rate < 32_000 {
        pcm_i16 = linear_resample_stereo_i16(&pcm_i16, sample_rate, 44_100);
        sample_rate = 44_100;
    } else if sample_rate > 192_000 {
        pcm_i16 = linear_resample_stereo_i16(&pcm_i16, sample_rate, 48_000);
        sample_rate = 48_000;
    }

    let total_frames = (pcm_i16.len() / 2) as u64;
    let duration_secs = total_frames as f64 / sample_rate as f64;
    let waveform_peaks = match cached_peaks {
        Some(existing) if !existing.is_empty() => existing.to_vec(),
        _ => compute_waveform_peaks(&pcm_i16, WAVEFORM_BUCKETS),
    };

    Ok(TrackAudio {
        pcm_i16,
        sample_rate,
        total_frames,
        duration_secs,
        waveform_peaks,
    })
}

#[allow(dead_code)]
pub fn decode_audio_file_fast(path: &Path, cached_peaks: Option<&[u8]>) -> Result<TrackAudio> {
    decode_audio_file_cancellable(path, cached_peaks, None)
}

#[allow(dead_code)]
pub fn decode_audio_file(path: &Path) -> Result<TrackAudio> {
    decode_audio_file_fast(path, None)
}

/// Builds headless `mpv` CLI arguments that decode any audio/video container to raw
/// stereo 48 kHz signed 16-bit little-endian PCM (e.g. Opus in MP4, MKV, WebM, AVI, AC3).
pub fn build_mpv_pcm_decode_args(input_path: &Path, out_pcm_path: &Path) -> Vec<String> {
    vec![
        "--no-config".to_string(),
        "--load-scripts=no".to_string(),
        "--no-ytdl".to_string(),
        "--no-terminal".to_string(),
        "--msg-level=all=no".to_string(),
        "--vid=no".to_string(),
        "--vo=null".to_string(),
        "--sub-auto=no".to_string(),
        "--sid=no".to_string(),
        "--audio-display=no".to_string(),
        "--ao=pcm".to_string(),
        "--ao-pcm-waveheader=no".to_string(),
        format!("--ao-pcm-file={}", out_pcm_path.display()),
        "--audio-channels=stereo".to_string(),
        "--audio-samplerate=48000".to_string(),
        "--audio-format=s16".to_string(),
        "--".to_string(),
        input_path.to_string_lossy().to_string(),
    ]
}

/// Parses raw interleaved stereo little-endian `i16` PCM bytes into `TrackAudio`.
pub fn parse_raw_stereo_s16_pcm(
    bytes: &[u8],
    sample_rate: u32,
    cached_peaks: Option<&[u8]>,
) -> Result<TrackAudio> {
    let usable_bytes = bytes.len() & !3usize; // multiple of 4 bytes (L: i16 + R: i16)
    anyhow::ensure!(usable_bytes >= 4, "Saída PCM vazia ou incompleta do mpv");
    validate_pcm_sample_count(usable_bytes / 2)?;

    let mut pcm_i16 = Vec::with_capacity(usable_bytes / 2);
    for chunk in bytes[..usable_bytes].chunks_exact(2) {
        pcm_i16.push(i16::from_le_bytes([chunk[0], chunk[1]]));
    }

    let sr = sample_rate.clamp(32_000, 192_000);
    let total_frames = (pcm_i16.len() / 2) as u64;
    let duration_secs = total_frames as f64 / sr as f64;
    let waveform_peaks = match cached_peaks {
        Some(existing) if !existing.is_empty() => existing.to_vec(),
        _ => compute_waveform_peaks(&pcm_i16, WAVEFORM_BUCKETS),
    };

    Ok(TrackAudio {
        pcm_i16,
        sample_rate: sr,
        total_frames,
        duration_secs,
        waveform_peaks,
    })
}

struct TempFileGuard(std::path::PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn decode_via_mpv_pcm(
    path: &Path,
    cached_peaks: Option<&[u8]>,
    cancel_flag: Option<&AtomicBool>,
) -> Result<TrackAudio> {
    use std::process::{Command, Stdio};
    use std::sync::atomic::AtomicU64;
    use std::time::Instant;

    static PCM_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    let Some(mpv_exe) = crate::video::find_mpv_binary() else {
        anyhow::bail!("mpv não encontrado para decodificação auxiliar PCM");
    };

    if cancel_flag.is_some_and(|c| c.load(Ordering::Relaxed)) {
        anyhow::bail!("Carregamento cancelado");
    }

    let seq = PCM_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp_path = std::env::temp_dir().join(format!("rustdj_pcm_{pid}_{seq}.pcm"));
    let guard = TempFileGuard(tmp_path.clone());

    let mut cmd = Command::new(mpv_exe);
    for arg in build_mpv_pcm_decode_args(path, &guard.0) {
        cmd.arg(arg);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .context("Falha ao iniciar mpv para extrair áudio PCM")?;

    let started = Instant::now();
    let status = loop {
        if cancel_flag.is_some_and(|c| c.load(Ordering::Relaxed)) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Carregamento cancelado");
        }
        if started.elapsed() > Duration::from_secs(90) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Tempo esgotado ao decodificar áudio via mpv");
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err.into());
            }
        }
    };

    anyhow::ensure!(
        status.success(),
        "mpv retornou erro ao extrair áudio PCM: {status}"
    );

    let pcm_len = std::fs::metadata(&guard.0)
        .with_context(|| format!("Falha ao inspecionar PCM temporário {:?}", guard.0))?
        .len();
    let max_bytes = (MAX_DECODED_PCM_SAMPLES as u64) * 2;
    anyhow::ensure!(
        pcm_len <= max_bytes,
        "Faixa excede o limite de memória segura (máx. ~30 min em RAM)"
    );

    let bytes = std::fs::read(&guard.0)
        .with_context(|| format!("Falha ao ler PCM temporário {:?}", guard.0))?;
    parse_raw_stereo_s16_pcm(&bytes, 48_000, cached_peaks)
}

/// Ultra-lightweight streaming decode for background BPM & waveform analysis:
/// Does NOT allocate a full 40 MB PCM buffer; streams packets directly into
/// a compact 400-bucket waveform peak array and a 32-second mono BPM window.
/// Checks `pause_flag` mid-decode so deck loading gets 100% CPU & disk immediately.
/// Falls back to headless `mpv --ao=pcm` when Symphonia cannot decode the container/codec.
pub fn decode_for_fast_analysis_with_pause(
    path: &Path,
    pause_flag: Option<&AtomicBool>,
) -> Result<FastAnalysisData> {
    match decode_fast_analysis_via_symphonia(path, pause_flag) {
        Ok(data) => Ok(data),
        Err(sym_err) => {
            if let Ok(audio) = decode_via_mpv_pcm(path, None, None) {
                let (mono_window, analysis_sr) = extract_mono_window_for_bpm(&audio, 32.0);
                let lufs_integrated =
                    crate::audio::dsp::compute_integrated_lufs(&audio.pcm_i16, audio.sample_rate);
                Ok(FastAnalysisData {
                    mono_window,
                    sample_rate: analysis_sr,
                    waveform_peaks: audio.waveform_peaks,
                    duration_secs: audio.duration_secs,
                    lufs_integrated,
                })
            } else {
                Err(sym_err)
            }
        }
    }
}

fn decode_fast_analysis_via_symphonia(
    path: &Path,
    pause_flag: Option<&AtomicBool>,
) -> Result<FastAnalysisData> {
    const ANALYSIS_IN_MEMORY_LIMIT: u64 = 16 * 1024 * 1024;
    let is_video = crate::library::is_supported_video_ext(path);
    let file_len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(u64::MAX);
    let mss = if !is_video && file_len <= ANALYSIS_IN_MEMORY_LIMIT {
        let bytes =
            std::fs::read(path).with_context(|| format!("Não foi possível abrir {:?}", path))?;
        MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default())
    } else {
        let file =
            File::open(path).with_context(|| format!("Não foi possível abrir {:?}", path))?;
        MediaSourceStream::new(Box::new(file), Default::default())
    };

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .with_context(|| format!("Formato não suportado para {:?}", path))?;

    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.channels.is_some())
        .or_else(|| {
            format
                .tracks()
                .iter()
                .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        })
        .context("Nenhuma faixa de áudio encontrada")?;

    let track_id = track.id;
    let mut sample_rate = track.codec_params.sample_rate.unwrap_or(44_100);
    let mut decim_factor = bpm_downsample_factor(sample_rate);
    let est_total_frames = track
        .codec_params
        .n_frames
        .unwrap_or(sample_rate as u64 * 210);

    // 32-second BPM window starting at ~25% of track (skips quiet intro)
    let window_frames = (sample_rate as u64 * 32).min(est_total_frames);
    let window_start = if est_total_frames > window_frames * 2 {
        est_total_frames / 4
    } else {
        0
    };
    let window_end = window_start + window_frames;

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .context("Codec de áudio não suportado")?;

    let mut mono_window: Vec<f32> =
        Vec::with_capacity((window_frames as usize / decim_factor.max(1)).max(1));
    let mut decim_acc: f32 = 0.0;
    let mut decim_count: usize = 0;
    let mut bucket_peaks: Vec<i32> = Vec::with_capacity(WAVEFORM_BUCKETS + 32);
    let frames_per_chunk = (est_total_frames / WAVEFORM_BUCKETS as u64).max(256);
    let mut chunk_max: i32 = 0;
    let mut chunk_count: u64 = 0;
    let mut total_frames: u64 = 0;
    let mut sample_buf: Option<SampleBuffer<i16>> = None;
    let mut lufs_acc = crate::audio::dsp::IntegratedLufsAccumulator::new(sample_rate);
    let mut packet_idx: u32 = 0;

    loop {
        if let Some(pause) = pause_flag
            && (packet_idx & 15) == 0
        {
            while pause.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        packet_idx = packet_idx.wrapping_add(1);

        let packet = match format.next_packet() {
            Ok(pkt) => pkt,
            Err(SymphoniaError::IoError(_)) => break,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(err) => return Err(err.into()),
        };

        if packet.track_id() != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(SymphoniaError::IoError(_)) => break,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(err) => return Err(err.into()),
        };

        let spec = *decoded.spec();
        if spec.rate > 0 && spec.rate != sample_rate {
            sample_rate = spec.rate;
            if total_frames == 0 {
                lufs_acc.set_sample_rate(sample_rate);
            }
            if mono_window.is_empty() && decim_count == 0 {
                decim_factor = bpm_downsample_factor(sample_rate);
            }
        }
        let ch = spec.channels.count().max(1);
        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }

        let buf = sample_buf.get_or_insert_with(|| {
            SampleBuffer::<i16>::new(decoded.capacity() as u64, spec)
        });
        if buf.capacity() < frames * ch {
            *buf = SampleBuffer::<i16>::new(decoded.capacity() as u64, spec);
        }
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();

        let inv_1ch = 1.0 / 32768.0;
        let inv_2ch = 0.5 / 32768.0;
        let inv_decim = 1.0 / (decim_factor as f32);
        let max_decim_samples = ((sample_rate as usize / decim_factor.max(1)) * 35).max(1);

        for f in 0..frames {
            let global_f = total_frames + f as u64;
            let (l, r) = if ch == 1 {
                let s = samples[f];
                (s, s)
            } else {
                (samples[f * ch], samples[f * ch + 1])
            };

            lufs_acc.push_i16(l, r);

            let peak = (l as i32).abs().max((r as i32).abs());
            if peak > chunk_max {
                chunk_max = peak;
            }
            chunk_count += 1;
            if chunk_count >= frames_per_chunk {
                bucket_peaks.push(chunk_max);
                chunk_max = 0;
                chunk_count = 0;
            }

            if global_f >= window_start
                && global_f < window_end
                && mono_window.len() < max_decim_samples
            {
                let m = if ch == 1 {
                    l as f32 * inv_1ch
                } else {
                    (l as f32 + r as f32) * inv_2ch
                };
                decim_acc += m;
                decim_count += 1;
                if decim_count >= decim_factor {
                    mono_window.push(decim_acc * inv_decim);
                    decim_acc = 0.0;
                    decim_count = 0;
                }
            }
        }

        total_frames += frames as u64;
    }

    if chunk_count > 0 {
        bucket_peaks.push(chunk_max);
    }

    anyhow::ensure!(
        total_frames > 0,
        "Arquivo sem amostras de áudio decodificáveis"
    );

    // Resample chunk peaks cleanly to WAVEFORM_BUCKETS
    let waveform_peaks = if bucket_peaks.is_empty() {
        vec![0u8; WAVEFORM_BUCKETS]
    } else {
        let mut out = Vec::with_capacity(WAVEFORM_BUCKETS);
        for b in 0..WAVEFORM_BUCKETS {
            let idx = (b * bucket_peaks.len()) / WAVEFORM_BUCKETS;
            let val = bucket_peaks[idx.min(bucket_peaks.len() - 1)];
            out.push(((val.min(32767) * 255) / 32767) as u8);
        }
        out
    };

    let duration_secs = total_frames as f64 / sample_rate.max(1) as f64;
    let analysis_sr = (sample_rate / decim_factor as u32).max(1);
    Ok(FastAnalysisData {
        mono_window,
        sample_rate: analysis_sr,
        waveform_peaks,
        duration_secs,
        lufs_integrated: lufs_acc.finish(),
    })
}

#[allow(dead_code)]
pub fn decode_for_fast_analysis(path: &Path) -> Result<FastAnalysisData> {
    decode_for_fast_analysis_with_pause(path, None)
}

/// Returns an integer decimation factor targeting ~11–12 kHz for lightweight
/// BPM detection on Core i3 (4x for 44.1/48 kHz, 8x for 88.2/96 kHz, 2x for 22.05/24 kHz).
#[inline]
pub fn bpm_downsample_factor(sample_rate: u32) -> usize {
    if sample_rate >= 88_000 {
        8
    } else if sample_rate >= 40_000 {
        4
    } else if sample_rate >= 20_000 {
        2
    } else {
        1
    }
}

pub fn extract_mono_window_for_bpm(audio: &TrackAudio, max_secs: f64) -> (Vec<f32>, u32) {
    let total = audio.total_frames as usize;
    if total == 0 || audio.sample_rate == 0 {
        return (Vec::new(), 11_025);
    }
    let window_frames = ((max_secs * audio.sample_rate as f64).round() as usize).min(total);
    let start_frame = if total > window_frames * 2 {
        total / 4
    } else if total > window_frames {
        (total - window_frames) / 2
    } else {
        0
    };
    let end_frame = (start_frame + window_frames).min(total);

    let factor = bpm_downsample_factor(audio.sample_rate);
    let out_sr = (audio.sample_rate / factor as u32).max(1);
    let out_len = (end_frame - start_frame) / factor;
    let mut mono = Vec::with_capacity(out_len);
    let inv = 0.5 / (32768.0 * factor as f32);

    let mut frame = start_frame;
    while frame + factor <= end_frame {
        let mut sum = 0.0_f32;
        for k in 0..factor {
            let idx = (frame + k) * 2;
            sum += audio.pcm_i16[idx] as f32 + audio.pcm_i16[idx + 1] as f32;
        }
        mono.push(sum * inv);
        frame += factor;
    }
    (mono, out_sr)
}

#[cfg(test)]
pub(crate) fn write_test_wav(path: &Path, sample_rate: u32, samples_stereo: &[f32]) -> Result<()> {
    use std::io::Write;
    let mut f = File::create(path)?;
    let num_channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let data_bytes = (samples_stereo.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let byte_rate = sample_rate * num_channels as u32 * (bits_per_sample as u32 / 8);
    let block_align = num_channels * (bits_per_sample / 8);

    f.write_all(b"RIFF")?;
    f.write_all(&riff_size.to_le_bytes())?;
    f.write_all(b"WAVE")?;
    f.write_all(b"fmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?; // PCM
    f.write_all(&num_channels.to_le_bytes())?;
    f.write_all(&sample_rate.to_le_bytes())?;
    f.write_all(&byte_rate.to_le_bytes())?;
    f.write_all(&block_align.to_le_bytes())?;
    f.write_all(&bits_per_sample.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data_bytes.to_le_bytes())?;
    for &s in samples_stereo {
        let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        f.write_all(&q.to_le_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decode_synthesized_wav() {
        let sr = 44_100u32;
        let frames = sr as usize; // 1.0 sec
        let mut stereo = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = (std::f64::consts::TAU * 440.0 * i as f64 / sr as f64).sin() as f32 * 0.7;
            stereo.push(s);
            stereo.push(s);
        }

        let wav_path = std::env::temp_dir().join("rustdj_test_sine.wav");
        write_test_wav(&wav_path, sr, &stereo).unwrap();

        let decoded = decode_audio_file(&wav_path).unwrap();
        let fast = decode_for_fast_analysis(&wav_path).unwrap();
        let (mono_ext, ext_sr) = extract_mono_window_for_bpm(&decoded, 32.0);
        let _ = std::fs::remove_file(&wav_path);

        assert_eq!(decoded.sample_rate, sr);
        assert_eq!(decoded.total_frames, frames as u64);
        assert!((decoded.duration_secs - 1.0).abs() < 0.01);
        assert_eq!(decoded.waveform_peaks.len(), WAVEFORM_BUCKETS);
        assert!(decoded.waveform_peaks[0] > 150);
        assert_eq!(fast.waveform_peaks.len(), WAVEFORM_BUCKETS);
        assert!((fast.duration_secs - 1.0).abs() < 0.02);
        // 4x integer decimation: 44_100 Hz -> 11_025 Hz
        assert_eq!(fast.sample_rate, 11_025);
        assert!((fast.mono_window.len() as i64 - 11_025).abs() <= 4);
        assert_eq!(ext_sr, 11_025);
        assert!((mono_ext.len() as i64 - 11_025).abs() <= 4);
        assert!(fast.lufs_integrated.is_some());
    }

    #[test]
    fn test_decode_low_sample_rate_upsamples() {
        let sr = 22_050u32;
        let frames = sr as usize / 2; // 0.5 sec
        let stereo = vec![0.25f32; frames * 2];
        let wav_path = std::env::temp_dir().join("rustdj_test_22k.wav");
        write_test_wav(&wav_path, sr, &stereo).unwrap();

        let decoded = decode_audio_file(&wav_path).unwrap();
        let _ = std::fs::remove_file(&wav_path);

        assert_eq!(decoded.sample_rate, 44_100);
        assert!((decoded.duration_secs - 0.5).abs() < 0.02);
    }

    #[test]
    fn test_mpv_pcm_decode_args_and_raw_s16_parse() {
        let args = build_mpv_pcm_decode_args(
            Path::new("C:\\Videos\\opus_clip.mp4"),
            Path::new("C:\\Temp\\out.pcm"),
        );
        assert!(args.iter().any(|a| a == "--vid=no"));
        assert!(args.iter().any(|a| a == "--vo=null"));
        assert!(args.iter().any(|a| a == "--ao=pcm"));
        assert!(args.iter().any(|a| a == "--ao-pcm-waveheader=no"));
        assert!(args.iter().any(|a| a == "--audio-channels=stereo"));
        assert!(args.iter().any(|a| a == "--audio-samplerate=48000"));
        assert!(args.iter().any(|a| a == "--audio-format=s16"));
        assert!(args.iter().any(|a| a.starts_with("--ao-pcm-file=")));
        assert_eq!(args.get(args.len() - 2).map(String::as_str), Some("--"));
        assert_eq!(
            args.last().map(String::as_str),
            Some("C:\\Videos\\opus_clip.mp4")
        );

        // 4 stereo frames (L, R i16 LE) + 2 trailing stray bytes that must be truncated safely
        let mut raw = Vec::new();
        for &(l, r) in &[(1000i16, -1000i16), (2000, -2000), (0, 3000), (-4000, 4000)] {
            raw.extend_from_slice(&l.to_le_bytes());
            raw.extend_from_slice(&r.to_le_bytes());
        }
        raw.extend_from_slice(&[0xAA, 0xBB]);

        let parsed = parse_raw_stereo_s16_pcm(&raw, 48_000, None).unwrap();
        assert_eq!(parsed.sample_rate, 48_000);
        assert_eq!(parsed.total_frames, 4);
        assert_eq!(parsed.pcm_i16.len(), 8);
        assert_eq!(parsed.pcm_i16[0], 1000);
        assert_eq!(parsed.pcm_i16[1], -1000);
        assert_eq!(parsed.pcm_i16[6], -4000);
        assert_eq!(parsed.pcm_i16[7], 4000);
        assert_eq!(parsed.waveform_peaks.len(), WAVEFORM_BUCKETS);

        assert!(parse_raw_stereo_s16_pcm(&[1, 2], 48_000, None).is_err());
    }

    #[test]
    fn test_validate_pcm_sample_count_guard() {
        assert!(validate_pcm_sample_count(MAX_DECODED_PCM_SAMPLES).is_ok());
        let err = validate_pcm_sample_count(MAX_DECODED_PCM_SAMPLES + 2)
            .expect_err("oversized PCM should fail");
        assert!(err.to_string().contains("memória segura"));
    }
}
