use crate::config::{AudioConfig, ChannelRouting};
use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, Device, FromSample, HostId, I24, SampleFormat, SizedSample, Stream, StreamConfig,
    SupportedBufferSize, U24,
};
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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
    pub fallback_used: bool,
    pub fallback_reason: Option<String>,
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
            fallback_used: false,
            fallback_reason: None,
            error_message: None,
        }
    }
}

pub fn asio_compiled_in() -> bool {
    cfg!(all(target_os = "windows", feature = "asio"))
}

pub fn default_internal_audio_config(devices: &[AudioDeviceInfo]) -> AudioConfig {
    let internal = devices
        .iter()
        .find(|d| d.host_name.eq_ignore_ascii_case("WASAPI"))
        .or_else(|| devices.iter().find(|d| !d.is_asio))
        .or_else(|| devices.first());

    if let Some(dev) = internal {
        AudioConfig {
            preferred_host: Some(dev.host_name.clone()),
            device_id: Some(dev.device_id.clone()),
            sample_rate: dev.default_sample_rate.clamp(44_100, 96_000),
            buffer_size: 256,
            routing: ChannelRouting::StereoMaster { left: 0, right: 1 },
        }
    } else {
        AudioConfig {
            preferred_host: if cfg!(target_os = "windows") {
                Some("WASAPI".to_string())
            } else {
                None
            },
            device_id: None,
            sample_rate: 48_000,
            buffer_size: 256,
            routing: ChannelRouting::StereoMaster { left: 0, right: 1 },
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn enumerate_audio_devices() -> Vec<AudioDeviceInfo> {
    enumerate_audio_devices_safe(true)
}

pub fn enumerate_audio_devices_safe(include_asio: bool) -> Vec<AudioDeviceInfo> {
    let mut hosts = cpal::available_hosts();
    // Place ASIO first when available, then WASAPI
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
        if is_asio && !include_asio {
            continue;
        }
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

fn device_unique_key(host_id: HostId, device: &Device) -> (String, String) {
    let dev_id = device
        .id()
        .map(|id| id.to_string())
        .or_else(|_| device.description().map(|d| d.name().to_string()))
        .unwrap_or_else(|_| "default".to_string());
    (host_id.name().to_string(), dev_id)
}

fn collect_candidate_devices(cfg: &AudioConfig) -> Vec<(HostId, Device, bool)> {
    let available = cpal::available_hosts();
    let mut out: Vec<(HostId, Device, bool)> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();

    let mut push_unique = |host_id: HostId, dev: Device, is_fallback: bool| {
        let key = device_unique_key(host_id, &dev);
        if seen.insert(key) {
            out.push((host_id, dev, is_fallback));
        }
    };

    let wants_asio = cfg
        .preferred_host
        .as_deref()
        .is_some_and(|h| h.eq_ignore_ascii_case("ASIO"));

    // Build ordered preferred hosts
    let mut preferred_hosts: Vec<HostId> = Vec::new();
    if let Some(pref) = &cfg.preferred_host
        && let Some(h) = available
            .iter()
            .copied()
            .find(|h| h.name().eq_ignore_ascii_case(pref))
    {
        preferred_hosts.push(h);
    }
    if wants_asio
        && let Some(asio) = available
            .iter()
            .copied()
            .find(|h| h.name().eq_ignore_ascii_case("ASIO"))
        && !preferred_hosts.contains(&asio)
    {
        preferred_hosts.push(asio);
    }

    // Tier 1: Exact saved device_id (external card or chosen device)
    if let Some(target_id) = &cfg.device_id {
        let mut search_hosts = preferred_hosts.clone();
        for &h in &available {
            if !wants_asio && h.name().eq_ignore_ascii_case("ASIO") {
                continue;
            }
            if !search_hosts.contains(&h) {
                search_hosts.push(h);
            }
        }
        for host_id in search_hosts {
            let Ok(host) = cpal::host_from_id(host_id) else {
                continue;
            };
            if let Ok(mut devs) = host.output_devices()
                && let Some(dev) = devs.find(|d| {
                    d.id().is_ok_and(|id| id.to_string() == *target_id)
                        || d.description().is_ok_and(|desc| desc.name() == target_id)
                })
            {
                push_unique(host_id, dev, false);
                break;
            }
        }
    } else {
        // Tier 2: Preferred host default when no specific device_id was pinned
        for &host_id in &preferred_hosts {
            let Ok(host) = cpal::host_from_id(host_id) else {
                continue;
            };
            if let Some(dev) = host.default_output_device() {
                push_unique(host_id, dev, false);
            }
        }
    }

    // Tier 3: Notebook internal / OS default sound card fallback (WASAPI on Windows, default host elsewhere)
    let mut os_fallback_hosts: Vec<HostId> = Vec::new();
    if let Some(wasapi) = available
        .iter()
        .copied()
        .find(|h| h.name().eq_ignore_ascii_case("WASAPI"))
    {
        os_fallback_hosts.push(wasapi);
    }
    let default_host_id = cpal::default_host().id();
    if !os_fallback_hosts.contains(&default_host_id) {
        os_fallback_hosts.push(default_host_id);
    }

    for host_id in os_fallback_hosts {
        let Ok(host) = cpal::host_from_id(host_id) else {
            continue;
        };
        let host_name = host_id.name();
        let is_fb = cfg.device_id.is_some()
            || cfg
                .preferred_host
                .as_deref()
                .is_some_and(|p| !p.eq_ignore_ascii_case(host_name));
        if let Some(dev) = host.default_output_device() {
            push_unique(host_id, dev, is_fb);
        }
        if let Ok(devs) = host.output_devices() {
            for dev in devs {
                push_unique(host_id, dev, true);
            }
        }
    }

    // Tier 4: Any remaining host/device in the system (skipping ASIO unless explicitly requested)
    for host_id in available {
        if !wants_asio && host_id.name().eq_ignore_ascii_case("ASIO") {
            continue;
        }
        let Ok(host) = cpal::host_from_id(host_id) else {
            continue;
        };
        if let Some(dev) = host.default_output_device() {
            push_unique(host_id, dev, true);
        }
        if let Ok(devs) = host.output_devices() {
            for dev in devs {
                push_unique(host_id, dev, true);
            }
        }
    }

    out
}

fn try_open_device_stream<M, F>(
    host_id: HostId,
    device: &Device,
    cfg: &AudioConfig,
    stream_error_flag: &Arc<AtomicBool>,
    make_render: &mut M,
) -> Result<(Stream, ActiveAudioStatus)>
where
    M: FnMut() -> F,
    F: FnMut(&mut [f32], usize, u32) + Send + 'static,
{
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

    // For ASIO use Fixed buffer; for WASAPI/internal cards use BufferSize::Default (far more reliable on Realtek/Intel)
    let (buffer_size_enum, effective_buf_frames) = if is_asio {
        if let Some((min, max)) = buf_range {
            let clamped = cfg.buffer_size.clamp(min, max).max(64);
            (BufferSize::Fixed(clamped), clamped)
        } else {
            let sz = cfg.buffer_size.clamp(64, 2048);
            (BufferSize::Fixed(sz), sz)
        }
    } else {
        (BufferSize::Default, cfg.buffer_size.max(128))
    };

    let primary_cfg = StreamConfig {
        channels: chosen_channels,
        sample_rate: chosen_rate,
        buffer_size: buffer_size_enum,
    };

    // Attempt A: Preferred stream config
    let primary_res = build_and_play_stream(
        device,
        chosen_format,
        primary_cfg,
        Arc::clone(stream_error_flag),
        make_render(),
    );

    if let Ok(stream) = primary_res {
        let latency_ms = (effective_buf_frames as f32 / chosen_rate.max(1) as f32) * 1000.0;
        return Ok((
            stream,
            ActiveAudioStatus {
                active: true,
                host_name,
                is_asio,
                device_name,
                sample_rate: chosen_rate,
                buffer_size: effective_buf_frames,
                channels: chosen_channels,
                latency_ms,
                fallback_used: false,
                fallback_reason: None,
                error_message: None,
            },
        ));
    }

    // Attempt B: Exact OS default config on the same device
    let fallback_rate = default_cfg.sample_rate().max(44_100);
    let fallback_ch = default_cfg.channels().max(1);
    let fallback_fmt = default_cfg.sample_format();
    let fallback_cfg = StreamConfig {
        channels: fallback_ch,
        sample_rate: fallback_rate,
        buffer_size: BufferSize::Default,
    };

    let stream = build_and_play_stream(
        device,
        fallback_fmt,
        fallback_cfg,
        Arc::clone(stream_error_flag),
        make_render(),
    )?;

    let latency_ms = (256.0 / fallback_rate as f32) * 1000.0;
    Ok((
        stream,
        ActiveAudioStatus {
            active: true,
            host_name,
            is_asio,
            device_name,
            sample_rate: fallback_rate,
            buffer_size: 256,
            channels: fallback_ch,
            latency_ms,
            fallback_used: false,
            fallback_reason: None,
            error_message: None,
        },
    ))
}

pub fn open_output_stream<M, F>(
    cfg: &AudioConfig,
    stream_error_flag: Arc<AtomicBool>,
    mut make_render: M,
) -> Result<(Stream, ActiveAudioStatus)>
where
    M: FnMut() -> F,
    F: FnMut(&mut [f32], usize, u32) + Send + 'static,
{
    let candidates = collect_candidate_devices(cfg);
    if candidates.is_empty() {
        anyhow::bail!("Nenhum dispositivo de saída de áudio disponível no sistema");
    }

    let mut first_error: Option<String> = None;
    for (host_id, device, is_fallback) in candidates {
        match try_open_device_stream(host_id, &device, cfg, &stream_error_flag, &mut make_render) {
            Ok((stream, mut status)) => {
                status.fallback_used = is_fallback || first_error.is_some();
                status.fallback_reason = first_error;
                return Ok((stream, status));
            }
            Err(err) => {
                log::warn!("Falha ao abrir dispositivo ({}): {err}", host_id.name());
                if first_error.is_none() {
                    first_error = Some(err.to_string());
                }
            }
        }
    }

    anyhow::bail!(
        "{}",
        first_error.unwrap_or_else(|| "Falha ao abrir qualquer dispositivo de saída".to_string())
    )
}

fn build_and_play_stream<F>(
    device: &Device,
    format: SampleFormat,
    stream_cfg: StreamConfig,
    stream_error_flag: Arc<AtomicBool>,
    render_frames: F,
) -> Result<Stream>
where
    F: FnMut(&mut [f32], usize, u32) + Send + 'static,
{
    let stream = match format {
        SampleFormat::F32 => {
            build_typed_stream::<f32, _>(device, stream_cfg, stream_error_flag, render_frames)?
        }
        SampleFormat::F64 => {
            build_typed_stream::<f64, _>(device, stream_cfg, stream_error_flag, render_frames)?
        }
        SampleFormat::I32 => {
            build_typed_stream::<i32, _>(device, stream_cfg, stream_error_flag, render_frames)?
        }
        SampleFormat::I24 => {
            build_typed_stream::<I24, _>(device, stream_cfg, stream_error_flag, render_frames)?
        }
        SampleFormat::I16 => {
            build_typed_stream::<i16, _>(device, stream_cfg, stream_error_flag, render_frames)?
        }
        SampleFormat::I8 => {
            build_typed_stream::<i8, _>(device, stream_cfg, stream_error_flag, render_frames)?
        }
        SampleFormat::U32 => {
            build_typed_stream::<u32, _>(device, stream_cfg, stream_error_flag, render_frames)?
        }
        SampleFormat::U24 => {
            build_typed_stream::<U24, _>(device, stream_cfg, stream_error_flag, render_frames)?
        }
        SampleFormat::U16 => {
            build_typed_stream::<u16, _>(device, stream_cfg, stream_error_flag, render_frames)?
        }
        SampleFormat::U8 => {
            build_typed_stream::<u8, _>(device, stream_cfg, stream_error_flag, render_frames)?
        }
        other => anyhow::bail!("Formato de amostra não suportado: {other}"),
    };
    stream
        .play()
        .context("Falha ao iniciar reprodução do stream")?;
    Ok(stream)
}

fn build_typed_stream<T, F>(
    device: &Device,
    config: StreamConfig,
    stream_error_flag: Arc<AtomicBool>,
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
            stream_error_flag.store(true, Ordering::Release);
            log::error!("Erro no stream de áudio (recuperação automática acionada): {err}");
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
        for dev in &devices {
            assert!(!dev.display_name.is_empty());
            assert!(dev.default_sample_rate > 0);
        }
    }

    #[test]
    fn test_default_internal_audio_config_prefers_non_asio() {
        let devices = vec![
            AudioDeviceInfo {
                host_name: "ASIO".to_string(),
                is_asio: true,
                device_id: "asio-usb".to_string(),
                display_name: "Placa Externa USB ASIO".to_string(),
                max_output_channels: 4,
                supported_sample_rates: vec![44_100, 48_000],
                default_sample_rate: 48_000,
                buffer_min: Some(64),
                buffer_max: Some(1024),
                default_format: "i32".to_string(),
            },
            AudioDeviceInfo {
                host_name: "WASAPI".to_string(),
                is_asio: false,
                device_id: "wasapi-realtek".to_string(),
                display_name: "Alto-falantes (Realtek Audio)".to_string(),
                max_output_channels: 2,
                supported_sample_rates: vec![44_100, 48_000],
                default_sample_rate: 48_000,
                buffer_min: None,
                buffer_max: None,
                default_format: "f32".to_string(),
            },
        ];

        let cfg = default_internal_audio_config(&devices);
        assert_eq!(cfg.preferred_host.as_deref(), Some("WASAPI"));
        assert_eq!(cfg.device_id.as_deref(), Some("wasapi-realtek"));
        assert_eq!(cfg.routing, ChannelRouting::StereoMaster { left: 0, right: 1 });
    }
}
