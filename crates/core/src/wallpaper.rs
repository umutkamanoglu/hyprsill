use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::parse_color;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum WallpaperMode {
    #[default]
    Color,
    Image,
    Slideshow,
    Video,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum WallpaperFit {
    #[default]
    Fill,
    Fit,
    Stretch,
    Center,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct WallpaperSource {
    pub mode: WallpaperMode,
    pub path: String,
    pub images: Vec<String>,
    pub fit: WallpaperFit,
    pub color: String,
}
impl Default for WallpaperSource {
    fn default() -> Self {
        Self {
            mode: WallpaperMode::Color,
            path: String::new(),
            images: Vec::new(),
            fit: WallpaperFit::Fill,
            color: "#18202a".into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MonitorWallpaper {
    pub monitor: String,
    #[serde(default)]
    pub mode: WallpaperMode,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub fit: WallpaperFit,
    #[serde(default = "default_wallpaper_color")]
    pub color: String,
}
fn default_wallpaper_color() -> String {
    "#18202a".into()
}
impl MonitorWallpaper {
    fn source(&self) -> WallpaperSource {
        WallpaperSource {
            mode: self.mode,
            path: self.path.clone(),
            images: self.images.clone(),
            fit: self.fit,
            color: self.color.clone(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Wallpaper {
    pub enabled: bool,
    pub mode: WallpaperMode,
    pub path: String,
    pub images: Vec<String>,
    pub fit: WallpaperFit,
    pub color: String,
    pub interval_seconds: u32,
    pub muted: bool,
    pub paused: bool,
    pub volume: u8,
    pub pause_on_fullscreen: bool,
    pub pause_on_battery: bool,
    pub monitors: Vec<MonitorWallpaper>,
}
impl Default for Wallpaper {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: WallpaperMode::Color,
            path: String::new(),
            images: Vec::new(),
            fit: WallpaperFit::Fill,
            color: "#18202a".into(),
            interval_seconds: 300,
            muted: true,
            paused: false,
            volume: 0,
            pause_on_fullscreen: true,
            pause_on_battery: true,
            monitors: Vec::new(),
        }
    }
}
impl Wallpaper {
    pub fn source(&self, monitor: &str) -> WallpaperSource {
        self.monitors
            .iter()
            .find(|m| m.monitor == monitor)
            .map(MonitorWallpaper::source)
            .unwrap_or_else(|| WallpaperSource {
                mode: self.mode,
                path: self.path.clone(),
                images: self.images.clone(),
                fit: self.fit,
                color: self.color.clone(),
            })
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            (5..=86400).contains(&self.interval_seconds),
            "wallpaper.interval_seconds must be 5..=86400"
        );
        ensure!(self.volume <= 100, "wallpaper.volume must be 0..=100");
        validate_source(
            &WallpaperSource {
                mode: self.mode,
                path: self.path.clone(),
                images: self.images.clone(),
                fit: self.fit,
                color: self.color.clone(),
            },
            self.enabled,
        )?;
        let mut monitors = std::collections::BTreeSet::new();
        for monitor in &self.monitors {
            ensure!(
                !monitor.monitor.trim().is_empty() && monitors.insert(&monitor.monitor),
                "wallpaper monitor names must be non-empty and unique"
            );
            validate_source(&monitor.source(), self.enabled)?;
        }
        Ok(())
    }
}

fn validate_source(source: &WallpaperSource, enabled: bool) -> Result<()> {
    parse_color(&source.color)?;
    ensure!(
        source.images.len() <= 1000,
        "a wallpaper playlist may contain at most 1000 images"
    );
    if enabled {
        match source.mode {
            WallpaperMode::Image | WallpaperMode::Video => ensure!(
                !source.path.trim().is_empty(),
                "image/video wallpaper requires a file path"
            ),
            WallpaperMode::Slideshow => ensure!(
                !source.images.is_empty() && source.images.iter().all(|p| !p.trim().is_empty()),
                "slideshow requires non-empty image paths"
            ),
            WallpaperMode::Color => {}
        }
    }
    Ok(())
}
