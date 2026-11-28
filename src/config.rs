//! The daemon's config file: settings fixed for as long as it runs.
//!
//! Read from `$XDG_CONFIG_HOME/video-effects-relay/config.toml` (by default
//! `~/.config/video-effects-relay/config.toml`), or from the file named by
//! `VIDEO_EFFECTS_RELAY_CONFIG`. A missing file means all the defaults; an
//! unknown key is an error, so a typo doesn't go unnoticed.
//!
//! ```toml
//! [v4l2-loopback]
//! enabled = false   # write frames to a v4l2loopback device too
//! width = 1920      # the device's format (even); while the loopback is
//! height = 1080     # enabled, the PipeWire camera offers only this format
//! framerate = 30    # frames per second
//! ```

use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    #[serde(rename = "v4l2-loopback")]
    pub loopback: LoopbackConfig,
}

/// Writing processed frames to a v4l2loopback device, for applications that
/// open `/dev/video*` directly.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LoopbackConfig {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
    pub framerate: u32,
}

impl Default for LoopbackConfig {
    fn default() -> Self {
        Self { enabled: false, width: 1920, height: 1080, framerate: 30 }
    }
}

/// v4l2loopback's default limit on either dimension.
const MAX_SIZE: u32 = 8192;

impl Config {
    /// Load the config file (see the module docs), or the defaults if there
    /// is none.
    pub fn load() -> Result<Self, String> {
        match config_path() {
            Some(path) if path.exists() => Self::read(&path),
            _ => Ok(Self::default()),
        }
    }

    fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        config.loopback.validate()?;
        Ok(config)
    }
}

impl LoopbackConfig {
    fn validate(&self) -> Result<(), String> {
        let Self { width, height, framerate, .. } = *self;
        if width == 0 || height == 0 || width > MAX_SIZE || height > MAX_SIZE {
            return Err(format!("v4l2-loopback: size {width}x{height} must be within 1..={MAX_SIZE}"));
        }
        // YUY2 stores pixels in pairs.
        if width % 2 != 0 {
            return Err(format!("v4l2-loopback: width {width} must be even"));
        }
        if !(1..=240).contains(&framerate) {
            return Err(format!("v4l2-loopback: framerate {framerate} must be within 1..=240"));
        }
        Ok(())
    }
}

/// Where the config file is: `VIDEO_EFFECTS_RELAY_CONFIG`, or the XDG location.
fn config_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("VIDEO_EFFECTS_RELAY_CONFIG").filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("video-effects-relay").join("config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_is_the_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
        assert!(!Config::default().loopback.enabled);
    }

    #[test]
    fn reads_every_setting() {
        let config = Config::parse(
            "[v4l2-loopback]\nenabled = true\nwidth = 1280\nheight = 720\nframerate = 60\n",
        )
        .unwrap();
        assert_eq!(
            config.loopback,
            LoopbackConfig { enabled: true, width: 1280, height: 720, framerate: 60 }
        );
    }

    #[test]
    fn missing_settings_keep_their_defaults() {
        let config = Config::parse("[v4l2-loopback]\nenabled = true\n").unwrap();
        assert_eq!(config.loopback, LoopbackConfig { enabled: true, ..Default::default() });
    }

    #[test]
    fn rejects_unknown_keys() {
        assert!(Config::parse("[v4l2-loopback]\nenable = true\n").is_err());
        assert!(Config::parse("[loopback]\nenabled = true\n").is_err());
    }

    #[test]
    fn rejects_bad_formats() {
        for bad in ["width = 1279", "width = 0", "height = 9000", "framerate = 0"] {
            assert!(Config::parse(&format!("[v4l2-loopback]\n{bad}\n")).is_err(), "{bad}");
        }
    }
}
