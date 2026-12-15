use anyhow::{Context, Result};
use std::fs::File;
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

pub const WAVEFORM_BUCKETS: usize = 400;

#[derive(Clone, Debug)]
pub struct TrackAudio {
    /// Interleaved stereo PCM in 16-bit signed integer format (halves RAM vs f32).
    pub pcm_i16: Vec<i16>,
    pub sample_rate: u32,
    pub total_frames: u64,
    pub duration_secs: f64,
    pub waveform_peaks: Vec<u8>,
}

#[inline]
fn sanitize_sample(x: f32) -> f32 {
    if x.is_finite() {
        x.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

fn linear_resample_stereo(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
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
        let l0 = input[idx0 * 2];
        let r0 = input[idx0 * 2 + 1];
        let l1 = input[idx1 * 2];
        let r1 = input[idx1 * 2 + 1];
        out.push(l0 + (l1 - l0) * frac);
        out.push(r0 + (r1 - r0) * frac);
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
        let end = (((b + 1) * total_frames) / buckets).max(start + 1).min(total_frames);
        let mut max_abs: i32 = 0;
        for frame in start..end {
            let l = (pcm_i16[frame * 2] as i32).abs();
            let r = (pcm_i16[frame * 2 + 1] as i32).abs();
            let m = l.max(r);
            if m > max_abs {
                max_abs = m;
            }
        }
        let byte = ((max_abs.min(32767) * 255) / 32767) as u8;
        peaks.push(byte);
    }
    peaks
}

pub fn decode_audio_file(path: &Path) -> Result<TrackAudio> {
    let file = File::open(path).with_context(|| format!("Não foi possível abrir {:?}", path))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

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
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .context("Nenhuma faixa de áudio encontrada")?;

    let track_id = track.id;
    let mut sample_rate = track.codec_params.sample_rate.unwrap_or(44_100);
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .context("Codec de áudio não suportado")?;

    let mut stereo_f32: Vec<f32> = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(pkt) => pkt,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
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

        let buf = sample_buf.get_or_insert_with(|| {
            SampleBuffer::<f32>::new(decoded.capacity() as u64, spec)
        });
        if buf.capacity() < frames * ch {
            *buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        }
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();

        stereo_f32.reserve(frames * 2);
        match ch {
            1 => {
                for &s in samples {
                    let v = sanitize_sample(s);
                    stereo_f32.push(v);
                    stereo_f32.push(v);
                }
            }
            2 => {
                for pair in samples.as_chunks::<2>().0 {
                    stereo_f32.push(sanitize_sample(pair[0]));
                    stereo_f32.push(sanitize_sample(pair[1]));
                }
            }
            _ => {
                for frame in samples.chunks_exact(ch) {
                    let l = sanitize_sample(frame[0]);
                    let r = sanitize_sample(frame[1]);
                    stereo_f32.push(l);
                    stereo_f32.push(r);
                }
            }
        }
    }

    anyhow::ensure!(!stereo_f32.is_empty(), "Arquivo sem amostras de áudio decodificáveis");

    // timestretch exige taxa entre 32 kHz e 192 kHz
    if sample_rate < 32_000 {
        stereo_f32 = linear_resample_stereo(&stereo_f32, sample_rate, 44_100);
        sample_rate = 44_100;
    } else if sample_rate > 192_000 {
        stereo_f32 = linear_resample_stereo(&stereo_f32, sample_rate, 48_000);
        sample_rate = 48_000;
    }

    let pcm_i16: Vec<i16> = stereo_f32
        .into_iter()
        .map(|s| (s.clamp(-1.0, 1.0) * 32767.0).round() as i16)
        .collect();

    let total_frames = (pcm_i16.len() / 2) as u64;
    let duration_secs = total_frames as f64 / sample_rate as f64;
    let waveform_peaks = compute_waveform_peaks(&pcm_i16, WAVEFORM_BUCKETS);

    Ok(TrackAudio {
        pcm_i16,
        sample_rate,
        total_frames,
        duration_secs,
        waveform_peaks,
    })
}

pub fn extract_mono_window_for_bpm(audio: &TrackAudio, max_secs: f64) -> (Vec<f32>, u32) {
    let total = audio.total_frames as usize;
    if total == 0 || audio.sample_rate == 0 {
        return (Vec::new(), 44_100);
    }
    let window_frames = ((max_secs * audio.sample_rate as f64).round() as usize).min(total);
    let start_frame = if total > window_frames {
        (total - window_frames) / 2
    } else {
        0
    };
    let end_frame = (start_frame + window_frames).min(total);

    let mut mono = Vec::with_capacity(end_frame - start_frame);
    let inv = 0.5 / 32768.0;
    for frame in start_frame..end_frame {
        let l = audio.pcm_i16[frame * 2] as f32;
        let r = audio.pcm_i16[frame * 2 + 1] as f32;
        mono.push((l + r) * inv);
    }
    (mono, audio.sample_rate)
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
        let _ = std::fs::remove_file(&wav_path);

        assert_eq!(decoded.sample_rate, sr);
        assert_eq!(decoded.total_frames, frames as u64);
        assert!((decoded.duration_secs - 1.0).abs() < 0.01);
        assert_eq!(decoded.waveform_peaks.len(), WAVEFORM_BUCKETS);
        assert!(decoded.waveform_peaks[0] > 150);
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
}
