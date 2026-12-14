use std::path::PathBuf;

use mycel_core::Power;
use serde::{Deserialize, Serialize};

/// Saved in `~/.config/mycel/settings.toml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub ram_gb: f64,
    pub vram_gb: f64,
    pub power: Power,
    pub tick_hz: f64,
    pub charts_height: f32,
    /// Bloom, glow and vignette on the views.
    pub effects: bool,
    pub bloom: f32,
    /// Corner brackets and readouts in watch mode.
    pub hud: bool,
    pub watch_dir: String,
    pub watch_auto: bool,
    pub recent: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            ram_gb: 20.0,
            vram_gb: 10.0,
            power: Power::Full,
            tick_hz: 60.0,
            charts_height: 420.0,
            effects: true,
            bloom: 0.22,
            hud: true,
            watch_dir: "~/mycel-in".into(),
            watch_auto: false,
            recent: Vec::new(),
        }
    }
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("mycel")
}

pub fn graphs_dir() -> PathBuf {
    config_dir().join("graphs")
}

impl Settings {
    pub fn path() -> PathBuf {
        config_dir().join("settings.toml")
    }

    pub fn load_from(path: &std::path::Path) -> Settings {
        std::fs::read_to_string(path).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, toml::to_string(self).map_err(std::io::Error::other)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip() {
        let s = Settings { ram_gb: 12.5, power: Power::Polite, ..Default::default() };
        let p = std::env::temp_dir().join(format!("mycel-settings-{}.toml", mycel_io::timestamp()));
        s.save_to(&p).unwrap();
        assert_eq!(Settings::load_from(&p), s);
        std::fs::write(&p, "ram_gb = 3.0\n").unwrap();
        assert_eq!(Settings::load_from(&p).ram_gb, 3.0);
        assert_eq!(Settings::load_from(&p).vram_gb, 10.0);
        std::fs::remove_file(p).unwrap();
    }
}
