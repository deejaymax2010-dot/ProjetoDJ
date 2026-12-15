use crate::config::AudioConfig;
use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, Device, FromSample, Host, HostId, I24, SampleFormat, SizedSample, Stream,
    StreamConfig, SupportedBufferSize, U24,
};
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub struct AudioDeviceInfo {
    pub host_name: String,
    pub is_asio: bool,
    pub device_id: String,
    pub display_name: String,
    pub max_output_channels: u16,
    pub supported_sample_rates: Vec<u32>,
    pub default_sample_rate: u32,
    #[allow(dead_code)]
    pub buffer_min: Option<u32>,
    #[allow(dead_code)]
    pub buffer_max: Option<u32>,
    #[allow(dead_code)]
    pub default_format: String,
}

#[derive(Clone, Debug)]
pub struct ActiveAudioStatus {
    pub active: bool,
    pub host_name: String,
    pub is_asio: bool,
    pub device_name: String,
    pub sample_rate: u32,
    pub buffer_size: u32,
    pub channels: u16,
    pub latency_ms: f32,
    pub error_message: Option<String>,
}

impl Default for ActiveAudioStatus {
    fn default() -> Self {
        Self {
            active: false,
            host_name: "Offline".to_string(),
            is_asio: false,
            device_name: "Sem dispositivo".to_string(),
            sample_rate: 48_000,
            buffer_size: 256,
            channels: 2,
            latency_ms: 0.0,
            error_message: None,
        }
    }
}

pub fn asio_compiled_in() -> bool {
    cfg!(all(target_os = "windows", feature = "asio"))
}

pub fn enumerate_audio_devices() -> Vec<AudioDeviceInfo> {
    let mut hosts = cpal::available_hosts();
    // Place ASIO first when available
    hosts.sort_by_key(|h| {
        if h.name().eq_ignore_ascii_case("ASIO") {
            0
        } else if h.name().eq_ignore_ascii_case("WASAPI") {
            1
        } else {
            2
        }
    });

    let mut out = Vec::new();
    for host_id in hosts {
        let host_name = host_id.name().to_string();
        let is_asio = host_name.eq_ignore_ascii_case("ASIO");
        let Ok(host) = cpal::host_from_id(host_id) else {
            continue;
        };
        let Ok(devices) = host.output_devices() else {
            continue;
        };

        for device in devices {
            let Ok(default_cfg) = device.default_output_config() else {
                continue;
            };
            let device_id = device
                .id()
                .map(|id| id.to_string())
                .unwrap_or_else(|_| "unknown".to_string());
            let display_name = device
                .description()
                .map(|d| d.name().to_string())
                .unwrap_or_else(|_| device_id.clone());

            let mut max_channels = default_cfg.channels();
            let mut rates = BTreeSet::new();
            let mut buf_min: Option<u32> = None;
            let mut buf_max: Option<u32> = None;

            if let SupportedBufferSize::Range { min, max } = default_cfg.buffer_size() {
                buf_min = Some(*min);
                buf_max = Some(*max);
            }

            if let Ok(ranges) = device.supported_output_configs() {
                for r in ranges {
                    max_channels = max_channels.max(r.channels());
                    if let SupportedBufferSize::Range { min, max } = r.buffer_size() {
                        buf_min = Some(buf_min.map_or(*min, |cur| cur.min(*min)));
                        buf_max = Some(buf_max.map_or(*max, |cur| cur.max(*max)));
                    }
                    for &sr in &[44_100u32, 48_000, 88_200, 96_000] {
                        if sr >= r.min_sample_rate() && sr <= r.max_sample_rate() {
                            rates.insert(sr);
                        }
                    }
                }
            }

            let mut default_sample_rate = default_cfg.sample_rate();
            if default_sample_rate == 0 {
                default_sample_rate = if rates.contains(&48_000) {
                    48_000
                } else {
                    rates.iter().copied().next().unwrap_or(48_000)
                };
            }
            if rates.is_empty() {
                rates.insert(default_sample_rate);
            }

            out.push(AudioDeviceInfo {
                host_name: host_name.clone(),
                is_asio,
                device_id,
                display_name,
                max_output_channels: max_channels,
                supported_sample_rates: rates.into_iter().collect(),
                default_sample_rate,
                buffer_min: buf_min,
                buffer_max: buf_max,
                default_format: default_cfg.sample_format().to_string(),
            });
        }
    }

    out
}

fn find_host_and_device(cfg: &AudioConfig) -> Result<(Host, HostId, Device)> {
    let available = cpal::available_hosts();
    let mut candidate_hosts: Vec<HostId> = Vec::new();

    if let Some(pref) = &cfg.preferred_host
        && let Some(h) = available
            .iter()
            .copied()
            .find(|h| h.name().eq_ignore_ascii_case(pref))
    {
        candidate_hosts.push(h);
    }

    // Prefer ASIO automatically when present on Windows
    if let Some(asio) = available
        .iter()
        .copied()
        .find(|h| h.name().eq_ignore_ascii_case("ASIO"))
        && !candidate_hosts.contains(&asio)
    {
        candidate_hosts.push(asio);
    }

    let default_host_id = cpal::default_host().id();
    if !candidate_hosts.contains(&default_host_id) {
        candidate_hosts.push(default_host_id);
    }

    for h in available {
        if !candidate_hosts.contains(&h) {
            candidate_hosts.push(h);
        }
    }

    if let Some(target_id) = &cfg.device_id {
        for &host_id in &candidate_hosts {
            let Ok(host) = cpal::host_from_id(host_id) else {
                continue;
            };
            if let Ok(mut devs) = host.output_devices()
                && let Some(dev) = devs.find(|d| {
                    d.id().is_ok_and(|id| id.to_string() == *target_id)
                        || d.description().is_ok_and(|desc| desc.name() == target_id)
                })
            {
                return Ok((host, host_id, dev));
            }
        }
    }

    for &host_id in &candidate_hosts {
        let Ok(host) = cpal::host_from_id(host_id) else {
            continue;
        };
        if let Some(dev) = host.default_output_device() {
            return Ok((host, host_id, dev));
        }
    }

    anyhow::bail!("Nenhum dispositivo de saída de áudio disponível no sistema")
}

pub fn open_output_stream<F>(
    cfg: &AudioConfig,
    render_frames: F,
) -> Result<(Stream, ActiveAudioStatus)>
where
    F: FnMut(&mut [f32], usize, u32) + Send + 'static,
{
    let (_host, host_id, device) = find_host_and_device(cfg)?;
    let host_name = host_id.name().to_string();
    let is_asio = host_name.eq_ignore_ascii_case("ASIO");
    let device_name = device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "Dispositivo Padrão".to_string());

    let default_cfg = device
        .default_output_config()
        .context("Falha ao consultar configuração padrão de saída")?;

    let mut chosen_channels = default_cfg.channels().max(1);
    let mut chosen_format = default_cfg.sample_format();
    let mut chosen_rate = if default_cfg.sample_rate() > 0 {
        default_cfg.sample_rate()
    } else {
        48_000
    };
    let mut buf_range: Option<(u32, u32)> = match default_cfg.buffer_size() {
        SupportedBufferSize::Range { min, max } => Some((*min, *max)),
        SupportedBufferSize::Unknown => None,
    };

    if let Ok(ranges) = device.supported_output_configs() {
        let all_ranges: Vec<_> = ranges.collect();
        // Prefer >= 2 channels and requested sample rate if supported
        let target_rate = cfg.sample_rate.clamp(32_000, 192_000);
        if let Some(best) = all_ranges
            .iter()
            .filter(|r| r.channels() >= 2)
            .max_by_key(|r| {
                let rate_match =
                    if target_rate >= r.min_sample_rate() && target_rate <= r.max_sample_rate() {
                        1000
                    } else {
                        0
                    };
                rate_match + r.channels() as i32
            })
        {
            chosen_channels = best.channels().max(2);
            chosen_format = best.sample_format();
            chosen_rate = if target_rate >= best.min_sample_rate()
                && target_rate <= best.max_sample_rate()
            {
                target_rate
            } else {
                best.max_sample_rate().clamp(44_100, 96_000)
            };
            if let SupportedBufferSize::Range { min, max } = best.buffer_size() {
                buf_range = Some((*min, *max));
            }
        }
    }

    let (buffer_size_enum, effective_buf_frames) = if let Some((min, max)) = buf_range {
        let clamped = cfg.buffer_size.clamp(min, max).max(64);
        (BufferSize::Fixed(clamped), clamped)
    } else if is_asio {
        let sz = cfg.buffer_size.clamp(64, 2048);
        (BufferSize::Fixed(sz), sz)
    } else {
        (BufferSize::Default, cfg.buffer_size.max(128))
    };

    let stream_cfg = StreamConfig {
        channels: chosen_channels,
        sample_rate: chosen_rate,
        buffer_size: buffer_size_enum,
    };

    let stream = match chosen_format {
        SampleFormat::F32 => build_typed_stream::<f32, _>(&device, stream_cfg, render_frames)?,
        SampleFormat::F64 => build_typed_stream::<f64, _>(&device, stream_cfg, render_frames)?,
        SampleFormat::I32 => build_typed_stream::<i32, _>(&device, stream_cfg, render_frames)?,
        SampleFormat::I24 => build_typed_stream::<I24, _>(&device, stream_cfg, render_frames)?,
        SampleFormat::I16 => build_typed_stream::<i16, _>(&device, stream_cfg, render_frames)?,
        SampleFormat::I8 => build_typed_stream::<i8, _>(&device, stream_cfg, render_frames)?,
        SampleFormat::U32 => build_typed_stream::<u32, _>(&device, stream_cfg, render_frames)?,
        SampleFormat::U24 => build_typed_stream::<U24, _>(&device, stream_cfg, render_frames)?,
        SampleFormat::U16 => build_typed_stream::<u16, _>(&device, stream_cfg, render_frames)?,
        SampleFormat::U8 => build_typed_stream::<u8, _>(&device, stream_cfg, render_frames)?,
        other => anyhow::bail!("Formato de amostra não suportado: {other}"),
    };

    stream.play().context("Falha ao iniciar reprodução do stream")?;

    let latency_ms = (effective_buf_frames as f32 / chosen_rate as f32) * 1000.0;
    let status = ActiveAudioStatus {
        active: true,
        host_name,
        is_asio,
        device_name,
        sample_rate: chosen_rate,
        buffer_size: effective_buf_frames,
        channels: chosen_channels,
        latency_ms,
        error_message: None,
    };

    Ok((stream, status))
}

fn build_typed_stream<T, F>(
    device: &Device,
    config: StreamConfig,
    mut render_frames: F,
) -> Result<Stream>
where
    T: SizedSample + FromSample<f32>,
    F: FnMut(&mut [f32], usize, u32) + Send + 'static,
{
    let channels = config.channels as usize;
    let sample_rate = config.sample_rate;
    let mut scratch = vec![0.0f32; 4096 * channels.max(1)];

    let stream = device.build_output_stream(
        config,
        move |output: &mut [T], _| {
            if scratch.len() < output.len() {
                scratch.resize(output.len(), 0.0);
            }
            let slice = &mut scratch[..output.len()];
            slice.fill(0.0);
            render_frames(slice, channels, sample_rate);
            for (dst, &src) in output.iter_mut().zip(slice.iter()) {
                *dst = T::from_sample(src);
            }
        },
        move |err| {
            log::error!("Erro no stream de áudio: {err}");
        },
        None,
    )?;

    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_enumerate_audio_devices_never_panics() {
        let devices = enumerate_audio_devices();
        // On headless Linux containers this can be 0 or >0; must succeed cleanly
        for dev in &devices {
            assert!(!dev.display_name.is_empty());
            assert!(dev.default_sample_rate > 0);
        }
    }
}
