use crate::{Config, parse_color};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub type Rgb = [f32; 3];
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Wallpaper,
    Manual,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeSettings {
    pub mode: ThemeMode,
    pub accent: String,
    pub source_monitor: String,
    pub radius: i32,
    pub panel_opacity: f32,
}
impl Default for ThemeSettings {
    fn default() -> Self {
        Self {
            mode: ThemeMode::Wallpaper,
            accent: "#8bb8ff".into(),
            source_monitor: String::new(),
            radius: 16,
            panel_opacity: 0.96,
        }
    }
}
impl ThemeSettings {
    pub fn validate(&self) -> Result<()> {
        parse_color(&self.accent)?;
        ensure!(
            (0..=32).contains(&self.radius),
            "theme.radius must be 0..=32"
        );
        ensure!(
            self.panel_opacity.is_finite() && (0.6..=1.0).contains(&self.panel_opacity),
            "theme.panel_opacity must be 0.6..=1"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThemeTokens {
    pub background: Rgb,
    pub surface: Rgb,
    pub elevated: Rgb,
    pub foreground: Rgb,
    pub secondary: Rgb,
    pub accent: Rgb,
    pub outline: Rgb,
    pub radius: f32,
    pub opacity: f32,
}
impl ThemeTokens {
    pub fn resolve(config: &Config, seed: Option<Rgb>) -> Self {
        let manual = config.theme.mode == ThemeMode::Manual;
        let mut accent = if manual {
            parse_color(&config.appearance.active_color).unwrap_or([0.55, 0.72, 1.0])
        } else {
            seed.unwrap_or_else(|| parse_color(&config.theme.accent).unwrap_or([0.55, 0.72, 1.0]))
        };
        // Keep generated colours legible on dark desktop surfaces.
        let l = luminance(accent);
        if !manual && l < 0.25 {
            accent = mix(accent, [1.0; 3], 0.45);
        }
        let background = if manual {
            parse_color(&config.appearance.background).unwrap_or([0.07; 3])
        } else {
            mix([0.045, 0.055, 0.075], accent, 0.035)
        };
        let foreground = if manual {
            parse_color(&config.appearance.foreground).unwrap_or([0.9; 3])
        } else {
            [0.90, 0.93, 0.97]
        };
        Self {
            background,
            surface: mix(background, accent, 0.065),
            elevated: mix(background, accent, 0.13),
            foreground,
            secondary: mix(background, foreground, 0.64),
            accent,
            outline: if manual {
                parse_color(&config.appearance.inactive_color).unwrap_or([0.2; 3])
            } else {
                mix(background, foreground, 0.17)
            },
            radius: config.theme.radius as f32,
            opacity: config.theme.panel_opacity,
        }
    }
}
pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}
pub fn luminance(c: Rgb) -> f32 {
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c[0]) + 0.7152 * linear(c[1]) + 0.0722 * linear(c[2])
}
