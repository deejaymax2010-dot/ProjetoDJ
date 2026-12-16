use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelRouting {
    StereoMaster {
        left: usize,
        right: usize,
    },
    MultiChannel {
        master_pair: (usize, usize),
        cue_pair: (usize, usize),
    },
    SplitMono {
        master_ch: usize,
        cue_ch: usize,
    },
}

impl Default for ChannelRouting {
    fn default() -> Self {
        Self::StereoMaster { left: 0, right: 1 }
    }
}

impl ChannelRouting {
    pub fn label_pt(&self) -> String {
        match self {
            Self::StereoMaster { left, right } => {
                format!("Estéreo Master (Canais {}/{})", left + 1, right + 1)
            }
            Self::MultiChannel {
                master_pair,
                cue_pair,
            } => format!(
                "Multicanal ASIO (Master {}/{} • Fone {}/{})",
                master_pair.0 + 1,
                master_pair.1 + 1,
                cue_pair.0 + 1,
                cue_pair.1 + 1
            ),
            Self::SplitMono { master_ch, cue_ch } => format!(
                "Split Mono (Master Canal {} • Fone Canal {})",
                master_ch + 1,
                cue_ch + 1
            ),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AudioConfig {
    pub preferred_host: Option<String>,
    pub device_id: Option<String>,
    pub sample_rate: u32,
    pub buffer_size: u32,
    pub routing: ChannelRouting,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            preferred_host: Some("ASIO".to_string()),
            device_id: None,
            sample_rate: 48_000,
            buffer_size: 256,
            routing: ChannelRouting::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutomixConfig {
    pub crossfade_secs: f32,
    pub trigger_remaining_secs: f32,
    pub sync_bpm: bool,
    pub skip_played: bool,
    pub loop_playlist: bool,
}

impl Default for AutomixConfig {
    fn default() -> Self {
        Self {
            crossfade_secs: 6.0,
            trigger_remaining_secs: 7.0,
            sync_bpm: true,
            skip_played: true,
            loop_playlist: false,
        }
    }
}

fn default_ui_font_scale() -> f32 {
    1.0
}

fn default_vh_pad_gain() -> f32 {
    1.0
}

fn default_vh_volume() -> f32 {
    1.0
}

fn default_vh_auto_duck() -> bool {
    true
}

fn default_lufs_target() -> f32 {
    -14.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VhPadConfig {
    pub label: String,
    pub path: Option<String>,
    #[serde(default = "default_vh_pad_gain")]
    pub gain: f32,
}

pub fn default_vh_pads() -> Vec<VhPadConfig> {
    (1..=8)
        .map(|idx| VhPadConfig {
            label: format!("VH {idx}"),
            path: None,
            gain: 1.0,
        })
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppConfig {
    pub audio: AudioConfig,
    pub automix: AutomixConfig,
    pub played_threshold_secs: f32,
    pub music_folders: Vec<String>,
    #[serde(default = "default_ui_font_scale")]
    pub ui_font_scale: f32,
    #[serde(default)]
    pub last_hd_folder: Option<String>,
    #[serde(default)]
    pub cache_dir: Option<String>,
    #[serde(default = "default_vh_pads")]
    pub vh_pads: Vec<VhPadConfig>,
    #[serde(default = "default_vh_volume")]
    pub vh_volume: f32,
    #[serde(default = "default_vh_auto_duck")]
    pub vh_auto_duck: bool,
    #[serde(default)]
    pub auto_lufs_normalize: bool,
    #[serde(default = "default_lufs_target")]
    pub lufs_target: f32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            audio: AudioConfig::default(),
            automix: AutomixConfig::default(),
            played_threshold_secs: 12.0,
            music_folders: Vec::new(),
            ui_font_scale: default_ui_font_scale(),
            last_hd_folder: None,
            cache_dir: None,
            vh_pads: default_vh_pads(),
            vh_volume: default_vh_volume(),
            vh_auto_duck: default_vh_auto_duck(),
            auto_lufs_normalize: false,
            lufs_target: default_lufs_target(),
        }
    }
}

pub fn data_dir() -> PathBuf {
    let base = dirs::data_local_dir()
        .map(|d| d.join("RustDJ"))
        .unwrap_or_else(|| PathBuf::from("./rustdj_data"));
    if let Err(err) = fs::create_dir_all(&base) {
        log::warn!("Falha ao criar diretório de dados {:?}: {err}", base);
        let fallback = PathBuf::from("./rustdj_data");
        let _ = fs::create_dir_all(&fallback);
        return fallback;
    }
    base
}

pub fn default_cache_dir() -> PathBuf {
    let dir = data_dir().join("cache");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn resolved_cache_dir(cfg: &AppConfig) -> PathBuf {
    if let Some(custom) = &cfg.cache_dir
        && !custom.trim().is_empty()
    {
        let p = PathBuf::from(custom.trim());
        if fs::create_dir_all(&p).is_ok() {
            return p;
        }
    }
    default_cache_dir()
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

pub fn db_path_for(cfg: &AppConfig) -> PathBuf {
    resolved_cache_dir(cfg).join("library.db")
}

#[allow(dead_code)]
pub fn db_path() -> PathBuf {
    default_cache_dir().join("library.db")
}

impl AppConfig {
    pub fn load() -> Self {
        let path = config_path();
        match fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|err| {
                log::warn!("Configuração inválida em {:?}, usando padrão: {err}", path);
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        fs::write(path, json)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_config_json_uses_new_defaults() {
        let legacy_json = r#"{
            "audio": {
                "preferred_host": "ASIO",
                "device_id": null,
                "sample_rate": 48000,
                "buffer_size": 256,
                "routing": { "StereoMaster": { "left": 0, "right": 1 } }
            },
            "automix": {
                "crossfade_secs": 6.0,
                "trigger_remaining_secs": 7.0,
                "sync_bpm": true,
                "skip_played": true,
                "loop_playlist": false
            },
            "played_threshold_secs": 20.0,
            "music_folders": ["C:\\Musicas"]
        }"#;

        let cfg: AppConfig = serde_json::from_str(legacy_json).expect("legacy json");
        assert!((cfg.ui_font_scale - 1.0).abs() < f32::EPSILON);
        assert!(cfg.last_hd_folder.is_none());
        assert_eq!(cfg.music_folders, vec!["C:\\Musicas"]);
    }
}
