use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    Direction, DwindleSettings, InputSettings, Layout, MotionProfile, ThemeMode, ThemeSettings,
    Wallpaper,
};

pub const EXAMPLE_CONFIG: &str = include_str!("../../../config/hyprsill.toml");

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub schema_version: u32,
    pub theme: ThemeSettings,
    pub motion: MotionProfile,
    pub input: InputSettings,
    pub dwindle: DwindleSettings,
    pub general: General,
    pub appearance: Appearance,
    pub animation: Animation,
    pub bar: Bar,
    pub wallpaper: Wallpaper,
    pub bindings: Vec<Binding>,
    pub rules: Vec<WindowRule>,
    pub workspaces: Vec<WorkspaceConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: 3,
            theme: ThemeSettings::default(),
            motion: MotionProfile::default(),
            input: InputSettings::default(),
            dwindle: DwindleSettings::default(),
            general: General::default(),
            appearance: Appearance::default(),
            animation: Animation::default(),
            bar: Bar::default(),
            wallpaper: Wallpaper::default(),
            bindings: Vec::new(),
            rules: Vec::new(),
            workspaces: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    pub layout: Layout,
    pub workspace_count: u8,
    pub gap_inner: i32,
    pub gap_outer: i32,
}
impl Default for General {
    fn default() -> Self {
        Self {
            layout: Layout::Dwindle,
            workspace_count: 9,
            gap_inner: 8,
            gap_outer: 12,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Appearance {
    pub active_color: String,
    pub inactive_color: String,
    pub background: String,
    pub foreground: String,
    pub border_width: i32,
    pub shadow_size: i32,
    pub blur: bool,
}
impl Default for Appearance {
    fn default() -> Self {
        Self {
            active_color: "#89b4fa".into(),
            inactive_color: "#45475a".into(),
            background: "#181825".into(),
            foreground: "#cdd6f4".into(),
            border_width: 2,
            shadow_size: 8,
            blur: true,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Animation {
    pub enabled: bool,
    pub duration_ms: u32,
    pub fps: u32,
}
impl Default for Animation {
    fn default() -> Self {
        Self {
            enabled: true,
            duration_ms: 160,
            fps: 60,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Bar {
    pub enabled: bool,
    pub height: i32,
    pub font: String,
    pub font_size: f32,
    pub floating: bool,
    pub margin: i32,
}
impl Default for Bar {
    fn default() -> Self {
        Self {
            enabled: true,
            height: 40,
            font: "Segoe UI".into(),
            font_size: 12.0,
            floating: true,
            margin: 12,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub keys: String,
    pub command: String,
    pub argument: Option<toml::Value>,
}

#[derive(Clone, Debug)]
pub enum Action {
    Focus(Direction),
    Move(Direction),
    Resize(Direction),
    Workspace(u8),
    SendWorkspace(u8),
    ToggleFloating,
    ToggleFullscreen,
    SetLayout(Layout),
    Launch(Vec<String>),
    Close,
    Reload,
    Settings,
    Launcher,
    Controls,
    ToggleSpecial,
    SendSpecial,
    Overview,
    Quit,
}

impl Binding {
    pub fn action(&self) -> Result<Action> {
        let string = || {
            self.argument
                .as_ref()
                .and_then(toml::Value::as_str)
                .context("argument must be a string")
        };
        let direction = || -> Result<Direction> {
            match string()? {
                "left" => Ok(Direction::Left),
                "right" => Ok(Direction::Right),
                "up" => Ok(Direction::Up),
                "down" => Ok(Direction::Down),
                _ => bail!("unknown direction"),
            }
        };
        let workspace = || -> Result<u8> {
            let n = self
                .argument
                .as_ref()
                .and_then(toml::Value::as_integer)
                .context("argument must be a workspace number")?;
            ensure!((1..=32).contains(&n), "workspace must be in 1..=32");
            Ok(n as u8)
        };
        Ok(match self.command.as_str() {
            "focus" => Action::Focus(direction()?),
            "move" => Action::Move(direction()?),
            "resize" => Action::Resize(direction()?),
            "workspace" => Action::Workspace(workspace()?),
            "send-workspace" => Action::SendWorkspace(workspace()?),
            "toggle-floating" => Action::ToggleFloating,
            "toggle-fullscreen" => Action::ToggleFullscreen,
            "layout" => Action::SetLayout(match string()? {
                "dwindle" => Layout::Dwindle,
                "master-stack" => Layout::MasterStack,
                _ => bail!("unknown layout"),
            }),
            "launch" => {
                let values = self
                    .argument
                    .as_ref()
                    .and_then(toml::Value::as_array)
                    .context("launch argument must be an array of strings")?;
                let args: Vec<String> = values
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .context("launch arguments must be strings")
                    })
                    .collect::<Result<_>>()?;
                ensure!(
                    !args.is_empty() && !args[0].is_empty(),
                    "launch requires an executable"
                );
                Action::Launch(args)
            }
            "close" => Action::Close,
            "reload" => Action::Reload,
            "settings" => Action::Settings,
            "launcher" => Action::Launcher,
            "controls" => Action::Controls,
            "toggle-special" => Action::ToggleSpecial,
            "send-special" => Action::SendSpecial,
            "overview" => Action::Overview,
            "quit" => Action::Quit,
            _ => bail!("unknown command: {}", self.command),
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WindowRule {
    pub class: Option<String>,
    pub process: Option<String>,
    pub title_contains: Option<String>,
    pub floating: Option<bool>,
    pub workspace: Option<u8>,
    pub monitor: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceConfig {
    pub monitor: String,
    pub index: u8,
    pub layout: Layout,
}

impl Config {
    pub fn parse(text: &str) -> Result<Self> {
        let tree: toml::Value = toml::from_str(text).context("parse config")?;
        let mut config: Self = tree.clone().try_into().context("parse config")?;
        ensure!(
            config.schema_version <= 3,
            "configuration is newer than this Hyprsill version"
        );
        if tree.get("theme").is_none() {
            let old = Appearance::default();
            if config.appearance.active_color != old.active_color
                || config.appearance.background != old.background
                || config.appearance.foreground != old.foreground
                || config.appearance.inactive_color != old.inactive_color
            {
                config.theme.mode = ThemeMode::Manual;
            }
            if config.bar.height == 30 {
                config.bar.height = 40;
            }
        }
        if tree.get("motion").is_none() && config.animation.duration_ms != 160 {
            config.motion.window_ms = config.animation.duration_ms;
        }
        config.schema_version = 3;
        config.validate()?;
        Ok(config)
    }

    pub fn to_toml(&self) -> Result<String> {
        self.validate()?;
        toml::to_string_pretty(self).context("serialize config")
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        Self::parse(&text)
    }

    pub fn validate(&self) -> Result<()> {
        self.theme.validate()?;
        self.motion.validate()?;
        ensure!(
            self.input.focus_delay_ms <= 1000,
            "input.focus_delay_ms must be 0..=1000"
        );
        ensure!(
            (0..=64).contains(&self.bar.margin),
            "bar.margin must be 0..=64"
        );
        self.wallpaper.validate()?;
        ensure!(
            (1..=32).contains(&self.general.workspace_count),
            "workspace_count must be 1..=32"
        );
        ensure!(
            (0..=128).contains(&self.general.gap_inner)
                && (0..=128).contains(&self.general.gap_outer),
            "gaps must be 0..=128"
        );
        ensure!(
            (0..=16).contains(&self.appearance.border_width)
                && (0..=32).contains(&self.appearance.shadow_size),
            "invalid decoration size"
        );
        ensure!(
            (16..=96).contains(&self.bar.height) && (6.0..=32.0).contains(&self.bar.font_size),
            "invalid bar size"
        );
        ensure!(
            !self.bar.font.trim().is_empty() && !self.bar.font.contains('\0'),
            "bar.font must be a non-empty font name"
        );
        ensure!(
            (15..=240).contains(&self.animation.fps) && self.animation.duration_ms <= 2000,
            "invalid animation settings"
        );
        for color in [
            &self.appearance.active_color,
            &self.appearance.inactive_color,
            &self.appearance.background,
            &self.appearance.foreground,
        ] {
            parse_color(color)?;
        }
        let mut keys = BTreeSet::new();
        for binding in &self.bindings {
            ensure!(
                keys.insert(binding.keys.to_ascii_lowercase()),
                "duplicate binding: {}",
                binding.keys
            );
            let action = binding
                .action()
                .with_context(|| format!("binding {}", binding.keys))?;
            if let Action::Workspace(n) | Action::SendWorkspace(n) = action {
                ensure!(
                    n <= self.general.workspace_count,
                    "binding workspace exceeds workspace_count"
                );
            }
        }
        ensure!(
            self.bindings.iter().any(|b| b.command == "quit"),
            "at least one quit binding is required"
        );
        let mut workspaces = BTreeSet::new();
        for ws in &self.workspaces {
            ensure!(
                !ws.monitor.trim().is_empty(),
                "workspace monitor name cannot be empty"
            );
            ensure!(
                (1..=self.general.workspace_count).contains(&ws.index),
                "invalid workspace index"
            );
            ensure!(
                workspaces.insert((&ws.monitor, ws.index)),
                "duplicate workspace configuration"
            );
        }
        for rule in &self.rules {
            for selector in [
                &rule.class,
                &rule.process,
                &rule.title_contains,
                &rule.monitor,
            ]
            .into_iter()
            .flatten()
            {
                ensure!(
                    !selector.trim().is_empty(),
                    "rule selectors and monitor names cannot be empty; omit unused fields"
                );
            }
            ensure!(
                rule.class.is_some() || rule.process.is_some() || rule.title_contains.is_some(),
                "rule requires a selector"
            );
            if let Some(n) = rule.workspace {
                ensure!(
                    (1..=self.general.workspace_count).contains(&n),
                    "invalid rule workspace"
                );
            }
        }
        Ok(())
    }

    pub fn layout_for(&self, monitor: &str, workspace: u8) -> Layout {
        self.workspaces
            .iter()
            .find(|w| w.monitor == monitor && w.index == workspace)
            .map(|w| w.layout)
            .unwrap_or(self.general.layout)
    }
}

pub fn parse_color(value: &str) -> Result<[f32; 3]> {
    let text = value.strip_prefix('#').context("colors must be #RRGGBB")?;
    ensure!(text.len() == 6 && text.is_ascii(), "colors must be #RRGGBB");
    let number = u32::from_str_radix(text, 16).context("invalid color")?;
    Ok([
        ((number >> 16) & 255) as f32 / 255.0,
        ((number >> 8) & 255) as f32 / 255.0,
        (number & 255) as f32 / 255.0,
    ])
}

pub fn config_path() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("APPDATA").context("APPDATA is unavailable")?)
            .join("hyprsill")
            .join("config.toml"),
    )
}
