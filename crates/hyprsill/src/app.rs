use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::Instant,
};

use anyhow::{Context, Result, bail, ensure};
use hyprsill_core::*;
use hyprsill_render::{Renderer, Wallpapers};
use hyprsill_ui::{SettingsRequest, SettingsWindow};
use hyprsill_windows as platform;
use platform::{
    Journal, Keyboard, TIMER_ANIMATION, TIMER_CLOCK, TIMER_CONFIG, WM_ACTION, WM_CONFIG, WM_EVENT,
    WM_SURFACE, window_id,
};
use windows_sys::Win32::{Foundation::*, UI::WindowsAndMessaging::*};

struct Transition {
    from: Rect,
    to: Rect,
    start: Instant,
    last_applied: Rect,
}

pub struct App {
    // Keyboard and visual resources disappear before the journal restores foreign windows.
    keyboard: Option<Keyboard>,
    settings: Option<SettingsWindow>,
    wallpapers: Wallpapers,
    renderer: Renderer,
    journal: Journal,
    desktop: Desktop,
    config: Config,
    config_path: PathBuf,
    target: HWND,
    hidden: BTreeSet<WindowId>,
    animations: BTreeMap<WindowId, Transition>,
    animation_interval: Option<u32>,
    targets: BTreeMap<WindowId, Rect>,
    dragging: Option<WindowId>,
    quitting: bool,
}

impl App {
    pub fn new(
        target: HWND,
        config: Config,
        config_path: PathBuf,
        journal: Journal,
    ) -> Result<Self> {
        platform::validate_bindings(&config.bindings)?;
        let keyboard = Keyboard::new(target, &config.bindings)?;
        let renderer = Renderer::new(target)?;
        let wallpapers = Wallpapers::new(
            target,
            config_path
                .parent()
                .context("configuration directory missing")?
                .to_path_buf(),
        )?;
        Ok(Self {
            keyboard: Some(keyboard),
            settings: None,
            wallpapers,
            renderer,
            journal,
            desktop: Desktop::default(),
            config,
            config_path,
            target,
            hidden: BTreeSet::new(),
            animations: BTreeMap::new(),
            animation_interval: None,
            targets: BTreeMap::new(),
            dragging: None,
            quitting: false,
        })
    }

    pub fn initialize(&mut self) -> Result<()> {
        self.refresh_monitors(true)?;
        for id in platform::enumerate_windows() {
            self.adopt(id);
        }
        self.foreground_changed(platform::foreground());
        self.reflow()?;
        unsafe {
            ensure!(
                SetTimer(self.target, TIMER_CLOCK, 60_000, None) != 0,
                "cannot create clock timer"
            );
        }
        Ok(())
    }

    fn adopt(&mut self, id: WindowId) {
        if self.desktop.windows.contains_key(&id) {
            return;
        }
        let Some(info) = platform::inspect(id) else {
            return;
        };
        let Some(monitor) = self
            .desktop
            .monitors
            .iter()
            .find(|m| m.name == info.monitor)
            .or(self.desktop.monitors.first())
        else {
            return;
        };
        let mut window = ManagedWindow {
            id,
            monitor: monitor.name.clone(),
            workspace: monitor.active_workspace,
            title: info.title,
            class: info.class,
            process: info.process,
            floating: info.floating,
            fullscreen: info.rect == monitor.bounds,
            minimized: false,
            float_rect: info.rect,
        };
        for rule in &self.config.rules {
            if rule
                .class
                .as_ref()
                .is_some_and(|class| !class.eq_ignore_ascii_case(&window.class))
                || rule
                    .process
                    .as_ref()
                    .is_some_and(|process| !process.eq_ignore_ascii_case(&window.process))
                || rule
                    .title_contains
                    .as_ref()
                    .is_some_and(|text| !window.title.contains(text))
            {
                continue;
            }
            if let Some(value) = rule.floating {
                window.floating = value;
            }
            if let Some(value) = rule.workspace {
                window.workspace = value;
            }
            if let Some(name) = &rule.monitor {
                if self.desktop.monitors.iter().any(|m| m.name == *name) {
                    window.monitor = name.clone();
                }
            }
        }
        if let Err(error) = self.journal.track(id) {
            eprintln!("Skipping window {id}: {error:#}");
            return;
        }
        if !window.floating {
            if let Err(error) = platform::unmaximize(id) {
                eprintln!("Skipping maximized window {id}: {error:#}");
                if let Err(error) = self.journal.release(id) {
                    eprintln!("Restore {id}: {error:#}");
                }
                return;
            }
        }
        let layout = self.config.layout_for(&window.monitor, window.workspace);
        self.desktop.insert(window, layout);
    }

    fn remove(&mut self, id: WindowId, restore: bool) -> Result<()> {
        self.animations.remove(&id);
        self.targets.remove(&id);
        self.hidden.remove(&id);
        if self.dragging == Some(id) {
            self.dragging = None;
        }
        self.desktop.remove(id);
        if restore {
            self.journal.release(id)?;
        } else {
            self.journal.forget(id)?;
        }
        Ok(())
    }

    fn relocate(&mut self, id: WindowId, monitor: String, workspace: u8) {
        let Some(mut window) = self.desktop.windows.get(&id).cloned() else {
            return;
        };
        self.desktop.remove(id);
        window.monitor = monitor;
        window.workspace = workspace;
        if let Some(monitor) = self
            .desktop
            .monitors
            .iter()
            .find(|m| m.name == window.monitor)
        {
            window.float_rect =
                platform::clamp_to_monitor(window.float_rect, self.renderer.layout_area(monitor));
        }
        let layout = self.config.layout_for(&window.monitor, workspace);
        self.desktop.insert(window, layout);
    }

    fn refresh_monitors(&mut self, reserve: bool) -> Result<()> {
        let previous: BTreeMap<_, _> = self
            .desktop
            .monitors
            .iter()
            .map(|m| (m.name.clone(), m.active_workspace))
            .collect();
        let mut monitors = platform::monitors();
        ensure!(!monitors.is_empty(), "no monitors are available");
        for monitor in &mut monitors {
            monitor.active_workspace = previous
                .get(&monitor.name)
                .copied()
                .unwrap_or(1)
                .min(self.config.general.workspace_count);
        }
        if reserve {
            self.renderer.sync_monitors(&monitors, &self.config)?;
        }
        // Explorer may have adjusted rcWork after AppBar registration.
        let fresh = platform::monitors();
        for monitor in &mut monitors {
            if let Some(updated) = fresh.iter().find(|m| m.name == monitor.name) {
                monitor.work = updated.work;
            }
        }
        self.desktop.monitors = monitors;
        self.wallpapers
            .sync(&self.desktop.monitors, &self.config.wallpaper)?;
        self.wallpaper_timer()?;
        let fallback = self.desktop.monitors[0].name.clone();
        if !self
            .desktop
            .monitors
            .iter()
            .any(|m| m.name == self.desktop.active_monitor)
        {
            self.desktop.active_monitor = fallback.clone();
        }
        let moves: Vec<_> = self
            .desktop
            .windows
            .values()
            .filter(|w| {
                !self.desktop.monitors.iter().any(|m| m.name == w.monitor)
                    || w.workspace > self.config.general.workspace_count
            })
            .map(|w| {
                (
                    w.id,
                    if self.desktop.monitors.iter().any(|m| m.name == w.monitor) {
                        w.monitor.clone()
                    } else {
                        fallback.clone()
                    },
                    w.workspace.min(self.config.general.workspace_count),
                )
            })
            .collect();
        for (id, name, workspace) in moves {
            self.relocate(id, name, workspace);
        }
        self.desktop.workspaces.retain(|(name, index), _| {
            self.desktop.monitors.iter().any(|m| m.name == *name)
                && *index <= self.config.general.workspace_count
        });
        for window in self.desktop.windows.values_mut() {
            if let Some(monitor) = self
                .desktop
                .monitors
                .iter()
                .find(|m| m.name == window.monitor)
            {
                window.float_rect = platform::clamp_to_monitor(
                    window.float_rect,
                    self.renderer.layout_area(monitor),
                );
            }
        }
        self.renderer.invalidate();
        Ok(())
    }

    fn foreground_changed(&mut self, id: WindowId) {
        if let Some(window) = self.desktop.windows.get(&id) {
            self.desktop.focused = Some(id);
            self.desktop.active_monitor = window.monitor.clone();
            if let Some(workspace) = self
                .desktop
                .workspaces
                .get_mut(&(window.monitor.clone(), window.workspace))
            {
                workspace.last_focus = Some(id);
            }
        } else {
            self.desktop.focused = None;
            if let Some(name) = platform::window_monitor(id) {
                self.desktop.active_monitor = name;
            }
        }
    }

    fn desired_positions(&self) -> BTreeMap<WindowId, Rect> {
        let mut output = BTreeMap::new();
        for monitor in &self.desktop.monitors {
            let area = self
                .renderer
                .layout_area(monitor)
                .inset(monitor.scale(self.config.general.gap_outer));
            let Some(ws) = self
                .desktop
                .workspaces
                .get(&(monitor.name.clone(), monitor.active_workspace))
            else {
                continue;
            };
            let tiled: Vec<_> = ws
                .order
                .iter()
                .filter(|id| {
                    self.desktop
                        .windows
                        .get(id)
                        .is_some_and(|w| !w.floating && !w.fullscreen && !w.minimized)
                })
                .copied()
                .collect();
            let gap = monitor.scale(self.config.general.gap_inner);
            match ws.layout {
                Layout::Dwindle => {
                    ws.tree
                        .arrange(area, gap, &tiled.iter().copied().collect(), &mut output)
                }
                Layout::MasterStack => {
                    output.extend(master_stack(&tiled, area, gap, ws.master_ratio))
                }
            }
            for id in &ws.order {
                if let Some(window) = self.desktop.windows.get(id).filter(|w| !w.minimized) {
                    if window.fullscreen {
                        output.insert(*id, monitor.bounds);
                    } else if window.floating {
                        output.insert(*id, window.float_rect);
                    }
                }
            }
        }
        // Account for DWM's invisible resize margins when fitting tiled windows.
        for (id, target) in &mut output {
            if self
                .desktop
                .windows
                .get(id)
                .is_some_and(|w| !w.floating && !w.fullscreen)
            {
                let (left, top, right, bottom) = platform::frame_insets(*id);
                target.x -= left;
                target.y -= top;
                target.width = (target.width + left + right).max(1);
                target.height = (target.height + top + bottom).max(1);
            }
        }
        output
    }

    fn reflow(&mut self) -> Result<()> {
        let stale: Vec<_> = self
            .desktop
            .windows
            .keys()
            .filter(|id| {
                !self
                    .journal
                    .entries
                    .get(id)
                    .is_some_and(|saved| saved.matches())
            })
            .copied()
            .collect();
        for id in stale {
            self.remove(id, false)?;
        }
        let ids: Vec<_> = self.desktop.windows.keys().copied().collect();
        for id in ids {
            let window = &self.desktop.windows[&id];
            let visible = self.desktop.visible(window);
            if !visible && !self.hidden.contains(&id) {
                self.journal.mark_hidden(id, true)?;
                self.hidden.insert(id);
                self.animations.remove(&id);
                platform::show(id, false);
            } else if visible && self.hidden.remove(&id) {
                platform::show(id, true);
                self.journal.mark_hidden(id, false)?;
            }
            if let Some(style) = self.journal.original_style(id) {
                if let Err(error) =
                    platform::set_borderless(id, style, !window.floating, window.fullscreen)
                {
                    eprintln!("Releasing window {id}: {error:#}");
                    self.remove(id, true)?;
                }
            }
        }
        let next = self.desired_positions();
        let now = Instant::now();
        let mut immediate = Vec::new();
        for (id, position) in &next {
            if self.dragging == Some(*id) {
                continue;
            }
            let current = platform::rect(*id).unwrap_or(*position);
            if self.targets.get(id) == Some(position) && self.animations.contains_key(id) {
                continue;
            }
            if current == *position {
                self.animations.remove(id);
                continue;
            }
            if self.config.animation.enabled && self.config.animation.duration_ms > 0 {
                self.animations.insert(
                    *id,
                    Transition {
                        from: current,
                        to: *position,
                        start: now,
                        last_applied: current,
                    },
                );
            } else {
                self.animations.remove(id);
                immediate.push((*id, *position));
            }
        }
        self.animations.retain(|id, _| next.contains_key(id));
        self.targets = next;
        platform::place_windows(&immediate)?;
        self.update_animation_timer()?;
        self.renderer.paint(&self.desktop, &self.config)
    }

    fn update_animation_timer(&mut self) -> Result<()> {
        let interval =
            (!self.animations.is_empty()).then(|| (1000 / self.config.animation.fps).max(1));
        if self.animation_interval == interval {
            return Ok(());
        }
        unsafe {
            if interval.is_none() {
                KillTimer(self.target, TIMER_ANIMATION);
            } else {
                ensure!(
                    SetTimer(self.target, TIMER_ANIMATION, interval.unwrap(), None) != 0,
                    "cannot start animation timer"
                );
            }
        }
        self.animation_interval = interval;
        Ok(())
    }

    fn animate(&mut self) -> Result<()> {
        if self.animations.is_empty() {
            return self.update_animation_timer();
        }
        let duration = self.config.animation.duration_ms.max(1) as f32;
        let mut finished = Vec::new();
        let mut positions = Vec::new();
        for (id, transition) in &mut self.animations {
            if !platform::exists(*id) {
                finished.push(*id);
                continue;
            }
            let t = (transition.start.elapsed().as_secs_f32() * 1000.0 / duration).min(1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            let position = transition.from.lerp(transition.to, eased);
            if position != transition.last_applied {
                positions.push((*id, position));
                transition.last_applied = position;
            }
            if t >= 1.0 {
                finished.push(*id);
            }
        }
        platform::place_windows(&positions)?;
        for id in finished {
            self.animations.remove(&id);
        }
        self.update_animation_timer()?;
        if !positions.is_empty() {
            self.renderer.paint(&self.desktop, &self.config)?;
        }
        Ok(())
    }

    fn switch_workspace(&mut self, monitor: &str, index: u8) -> Result<()> {
        self.activate_workspace(monitor, index, None)
    }

    fn activate_workspace(
        &mut self,
        monitor: &str,
        index: u8,
        preferred: Option<WindowId>,
    ) -> Result<()> {
        ensure!(
            (1..=self.config.general.workspace_count).contains(&index),
            "workspace out of range"
        );
        if let Some(m) = self.desktop.monitors.iter_mut().find(|m| m.name == monitor) {
            m.active_workspace = index;
        } else {
            return Ok(());
        }
        self.desktop.active_monitor = monitor.into();
        self.reflow()?;
        let remembered = self
            .desktop
            .workspaces
            .get(&(monitor.into(), index))
            .and_then(|ws| ws.last_focus)
            .filter(|id| self.desktop.windows.get(id).is_some_and(|w| !w.minimized))
            .or_else(|| self.desktop.visible_ids(monitor).first().copied());
        let focus = preferred
            .filter(|id| {
                self.desktop
                    .windows
                    .get(id)
                    .is_some_and(|w| w.monitor == monitor && w.workspace == index && !w.minimized)
            })
            .or(remembered);
        if let Some(id) = focus {
            self.request_focus(id);
        } else {
            self.desktop.focused = None;
        }
        self.renderer.paint(&self.desktop, &self.config)
    }

    fn request_focus(&mut self, id: WindowId) {
        if !self
            .desktop
            .windows
            .get(&id)
            .is_some_and(|w| self.desktop.visible(w) && !w.minimized)
        {
            return;
        }
        if platform::foreground() == id || platform::focus(id) {
            self.foreground_changed(id);
        } else {
            eprintln!("Windows declined focus for {id}");
        }
    }

    fn action(&mut self, action: Action) -> Result<()> {
        let focused = self.desktop.focused;
        match action {
            Action::Quit => {
                self.quitting = true;
                return Ok(());
            }
            Action::Reload => return self.reload(),
            Action::Settings => return self.open_settings(),
            Action::Launch(args) => {
                use std::os::windows::process::CommandExt;
                if let Err(error) = std::process::Command::new(&args[0])
                    .args(&args[1..])
                    .creation_flags(windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE)
                    .spawn()
                {
                    eprintln!("Cannot launch {}: {error}", args[0]);
                }
                return Ok(());
            }
            Action::Workspace(index) => {
                return self.switch_workspace(&self.desktop.active_monitor.clone(), index);
            }
            Action::SetLayout(layout) => {
                let monitor = self.desktop.active_monitor.clone();
                let index = self
                    .desktop
                    .monitors
                    .iter()
                    .find(|m| m.name == monitor)
                    .map(|m| m.active_workspace)
                    .unwrap_or(1);
                self.desktop.workspace_mut(&monitor, index, layout).layout = layout;
            }
            _ => {
                let Some(id) = focused else {
                    return Ok(());
                };
                let Some(window) = self.desktop.windows.get(&id).cloned() else {
                    return Ok(());
                };
                match action {
                    Action::Focus(direction) | Action::Move(direction) => {
                        let mut positions = self.targets.clone();
                        positions.retain(|id, _| {
                            self.desktop.windows.get(id).is_some_and(|w| {
                                self.desktop.visible(w)
                                    && !w.minimized
                                    && (!matches!(action, Action::Move(_))
                                        || w.floating == window.floating)
                            })
                        });
                        let Some(other) = neighbor(id, direction, &positions) else {
                            return Ok(());
                        };
                        if matches!(action, Action::Focus(_)) {
                            self.request_focus(other);
                            return self.renderer.paint(&self.desktop, &self.config);
                        } else {
                            let target_window = self.desktop.windows[&other].clone();
                            if window.monitor == target_window.monitor
                                && window.workspace == target_window.workspace
                            {
                                if let Some(ws) = self
                                    .desktop
                                    .workspaces
                                    .get_mut(&(window.monitor.clone(), window.workspace))
                                {
                                    let a = ws.order.iter().position(|w| *w == id);
                                    let b = ws.order.iter().position(|w| *w == other);
                                    if let (Some(a), Some(b)) = (a, b) {
                                        ws.order.swap(a, b);
                                        ws.tree.swap(id, other);
                                    }
                                }
                                if window.floating {
                                    self.desktop.windows.get_mut(&id).unwrap().float_rect =
                                        target_window.float_rect;
                                    self.desktop.windows.get_mut(&other).unwrap().float_rect =
                                        window.float_rect;
                                }
                            } else {
                                self.relocate(id, target_window.monitor, target_window.workspace);
                                self.relocate(other, window.monitor, window.workspace);
                            }
                            self.request_focus(id);
                        }
                    }
                    Action::Resize(direction) => {
                        let vertical = matches!(direction, Direction::Left | Direction::Right);
                        let delta = if matches!(direction, Direction::Left | Direction::Up) {
                            -0.05
                        } else {
                            0.05
                        };
                        if window.floating {
                            let window = self.desktop.windows.get_mut(&id).unwrap();
                            if vertical {
                                window.float_rect.width =
                                    (window.float_rect.width + (delta * 640.0) as i32).max(96);
                            } else {
                                window.float_rect.height =
                                    (window.float_rect.height + (delta * 640.0) as i32).max(64);
                            }
                            if let Some(monitor) = self
                                .desktop
                                .monitors
                                .iter()
                                .find(|m| m.name == window.monitor)
                            {
                                window.float_rect = platform::clamp_to_monitor(
                                    window.float_rect,
                                    self.renderer.layout_area(monitor),
                                );
                            }
                        } else if let Some(ws) = self
                            .desktop
                            .workspaces
                            .get_mut(&(window.monitor, window.workspace))
                        {
                            if ws.layout == Layout::MasterStack {
                                ws.master_ratio = (ws.master_ratio + delta).clamp(0.1, 0.9);
                            } else {
                                ws.tree.resize(id, vertical, delta);
                            }
                        }
                    }
                    Action::ToggleFloating => {
                        let window = self.desktop.windows.get_mut(&id).unwrap();
                        window.floating = !window.floating;
                        window.fullscreen = false;
                        if window.floating {
                            window.float_rect = platform::rect(id).unwrap_or(window.float_rect);
                        }
                    }
                    Action::ToggleFullscreen => {
                        let enabled = !window.fullscreen;
                        for other in self.desktop.windows.values_mut().filter(|w| {
                            w.monitor == window.monitor && w.workspace == window.workspace
                        }) {
                            other.fullscreen = enabled && other.id == id;
                        }
                    }
                    Action::SendWorkspace(index) => {
                        self.relocate(id, window.monitor.clone(), index);
                        if let Some(other) = self
                            .desktop
                            .visible_ids(&window.monitor)
                            .into_iter()
                            .find(|other| *other != id)
                        {
                            self.request_focus(other);
                        } else {
                            self.desktop.focused = None;
                        }
                    }
                    Action::Close => platform::close(id),
                    _ => {}
                }
            }
        }
        self.reflow()
    }

    fn reload(&mut self) -> Result<()> {
        if let Some(settings) = &self.settings {
            if std::fs::read(&self.config_path).ok().as_ref() != Some(&settings.expected_bytes) {
                settings.report("Ayar dosyası dışarıdan değişti. Kaydetmeden önce pencereyi kapatıp yeniden açın.");
            }
            return Ok(());
        }
        let config = match Config::load(&self.config_path).and_then(|config| {
            platform::validate_bindings(&config.bindings)?;
            Ok(config)
        }) {
            Ok(config) => config,
            Err(error) => {
                eprintln!("Configuration unchanged: {error:#}");
                return Ok(());
            }
        };
        if config.to_toml()? == self.config.to_toml()? {
            return Ok(());
        }
        if let Err(error) = self.apply_configuration(config) {
            eprintln!("Configuration unchanged: {error:#}");
        }
        Ok(())
    }

    fn install_configuration(&mut self, config: Config) -> Result<()> {
        platform::validate_bindings(&config.bindings)?;
        self.keyboard.take();
        match Keyboard::new(self.target, &config.bindings) {
            Ok(keyboard) => self.keyboard = Some(keyboard),
            Err(error) => {
                self.keyboard = Some(
                    Keyboard::new(self.target, &self.config.bindings)
                        .context("cannot restore previous shortcuts")?,
                );
                eprintln!("Configuration unchanged: {error:#}");
                return Err(error);
            }
        }
        self.config = config;
        self.wallpapers.invalidate();
        for ((monitor, index), ws) in &mut self.desktop.workspaces {
            ws.layout = self.config.layout_for(monitor, *index);
        }
        self.animations.clear();
        self.refresh_monitors(true)?;
        self.targets.clear();
        self.reflow()?;
        eprintln!("Configuration reloaded");
        self.wallpapers
            .tick(&self.desktop, &self.config.wallpaper)?;
        Ok(())
    }

    fn apply_configuration(&mut self, config: Config) -> Result<()> {
        config.validate()?;
        platform::validate_bindings(&config.bindings)?;
        let previous = self.config.clone();
        match self.install_configuration(config) {
            Ok(()) => Ok(()),
            Err(error) => {
                if let Err(restore) = self.install_configuration(previous) {
                    self.quitting = true;
                    bail!(
                        "Ayar uygulanamadı: {error:#}. Önceki durum geri alınamadı: {restore:#}. Pencereler geri yüklenerek kapanılıyor."
                    );
                }
                Err(error)
            }
        }
    }

    pub fn open_settings(&mut self) -> Result<()> {
        if let Some(settings) = &self.settings {
            settings.show();
            return Ok(());
        }
        self.settings = Some(SettingsWindow::new(
            self.target,
            &self.config,
            self.config_path.clone(),
            &self.desktop.monitors,
        )?);
        Ok(())
    }

    fn settings_command(&mut self, sender: HWND, command: usize) -> Result<()> {
        let Some(mut settings) = self.settings.take() else {
            return Ok(());
        };
        let request = match settings.handle(sender, command) {
            Ok(request) => request,
            Err(error) => {
                settings.report_error(&format!("{error:#}"));
                self.settings = Some(settings);
                return Ok(());
            }
        };
        let result = match request {
            Some(SettingsRequest::Apply(config)) => self
                .apply_configuration(config.clone())
                .and_then(|_| settings.accepted(&config, None)),
            Some(SettingsRequest::Save(config)) => {
                let previous = self.config.clone();
                self.apply_configuration(config.clone()).and_then(|_| {
                    match platform::save_config(&settings.path, &config, &settings.expected_bytes) {
                        Ok(bytes) => settings.accepted(&config, Some(bytes)),
                        Err(error) => {
                            if let Err(restore) = self.apply_configuration(previous) {
                                self.quitting = true;
                                return Err(restore.context(format!("Kaydedilemedi: {error:#}")));
                            }
                            Err(error)
                        }
                    }
                })
            }
            Some(SettingsRequest::Close(previous)) => {
                if let Some(previous) = previous {
                    if let Err(error) = self.apply_configuration(previous) {
                        settings.report_error(&format!("{error:#}"));
                        self.settings = Some(settings);
                        return Ok(());
                    }
                }
                drop(settings);
                return self.reload();
            }
            None => Ok(()),
        };
        if let Err(error) = result {
            settings.report_error(&format!("{error:#}"));
        }
        self.settings = Some(settings);
        self.wallpaper_errors();
        Ok(())
    }

    fn wallpaper_timer(&self) -> Result<()> {
        unsafe {
            if self.wallpapers.needs_timer() {
                ensure!(
                    SetTimer(self.target, platform::TIMER_WALLPAPER, 1000, None) != 0,
                    "start wallpaper timer"
                );
            } else {
                KillTimer(self.target, platform::TIMER_WALLPAPER);
            }
        }
        Ok(())
    }
    fn wallpaper_errors(&mut self) {
        for error in self.wallpapers.take_errors() {
            eprintln!("Wallpaper: {error}");
            if let Some(settings) = &self.settings {
                settings.report(&format!("Duvar kâğıdı: {error}"));
            }
        }
    }

    fn event(&mut self, event: u32, id: WindowId) -> Result<()> {
        match event {
            EVENT_OBJECT_DESTROY => {
                if self.desktop.windows.contains_key(&id) {
                    self.remove(id, false)?;
                    self.reflow()?;
                }
            }
            EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW => {
                self.adopt(id);
                if !self.desktop.windows.contains_key(&id) {
                    return Ok(());
                }
                if self.hidden.contains(&id) {
                    // An application tried to reveal an inactive workspace.
                    platform::show(id, false);
                } else if let Some(window) = self.desktop.windows.get_mut(&id) {
                    window.minimized = false;
                }
                self.reflow()?;
            }
            EVENT_OBJECT_HIDE => {
                if !self.hidden.contains(&id) {
                    if let Some(window) = self.desktop.windows.get_mut(&id) {
                        window.minimized = true;
                        self.reflow()?;
                    }
                }
            }
            EVENT_SYSTEM_FOREGROUND => {
                // WinEvents are queued; a superseded focus event must not switch
                // workspaces back or steal focus from the actual foreground window.
                if platform::foreground() != id {
                    return Ok(());
                }
                let known = self.desktop.windows.contains_key(&id);
                self.adopt(id);
                if let Some(window) = self.desktop.windows.get(&id).cloned() {
                    if !self.desktop.visible(&window) {
                        self.activate_workspace(&window.monitor, window.workspace, Some(id))?;
                    } else if !known {
                        self.reflow()?;
                    }
                }
                self.foreground_changed(id);
                self.renderer.paint(&self.desktop, &self.config)?;
            }
            EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MINIMIZEEND => {
                self.adopt(id);
                if let Some(window) = self.desktop.windows.get_mut(&id) {
                    window.minimized = platform::minimized(id);
                }
                self.reflow()?;
            }
            EVENT_SYSTEM_MOVESIZESTART => {
                if self.desktop.windows.contains_key(&id) {
                    self.dragging = Some(id);
                    self.animations.remove(&id);
                    self.update_animation_timer()?;
                }
            }
            EVENT_SYSTEM_MOVESIZEEND => {
                if self.dragging == Some(id) {
                    self.dragging = None;
                    let monitor = platform::window_monitor(id);
                    let destination = monitor
                        .as_ref()
                        .and_then(|name| self.desktop.monitors.iter().find(|m| m.name == *name))
                        .map(|m| (m.name.clone(), m.active_workspace));
                    if let Some(window) = self.desktop.windows.get_mut(&id) {
                        if window.floating {
                            window.float_rect = platform::rect(id).unwrap_or(window.float_rect);
                        }
                    }
                    if let Some((name, index)) = destination {
                        if self
                            .desktop
                            .windows
                            .get(&id)
                            .is_some_and(|w| w.monitor != name)
                        {
                            self.relocate(id, name, index);
                        }
                    }
                    self.targets.remove(&id);
                    self.reflow()?;
                }
            }
            EVENT_OBJECT_LOCATIONCHANGE => {
                if !self.animations.contains_key(&id) {
                    if let Some(window) = self.desktop.windows.get_mut(&id) {
                        if window.floating {
                            window.float_rect = platform::rect(id).unwrap_or(window.float_rect);
                        }
                    }
                    if self.desktop.windows.contains_key(&id) {
                        self.renderer.paint(&self.desktop, &self.config)?;
                    }
                }
            }
            EVENT_OBJECT_NAMECHANGE => {
                if !self.desktop.windows.contains_key(&id) {
                    self.adopt(id);
                    if self.desktop.windows.contains_key(&id) {
                        self.reflow()?;
                    }
                }
                if let Some(window) = self.desktop.windows.get_mut(&id) {
                    window.title = platform::title(id);
                    self.renderer.paint(&self.desktop, &self.config)?;
                }
            }
            EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED => {
                self.adopt(id);
                if let Some(window) = self.desktop.windows.get_mut(&id) {
                    window.minimized = platform::is_cloaked(id) || platform::minimized(id);
                    self.reflow()?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn run(&mut self) -> Result<()> {
        let mut message = MSG::default();
        while !self.quitting {
            let status = if let Some(deferred) = platform::deferred_message() {
                message = deferred;
                1
            } else {
                unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) }
            };
            if status == 0 {
                break;
            }
            if status == -1 {
                bail!(platform::last_error("GetMessageW"));
            }
            if (WM_KEYFIRST..=WM_KEYLAST).contains(&message.message)
                && self
                    .settings
                    .as_ref()
                    .is_some_and(|settings| settings.is_dialog_message(&message))
            {
                continue;
            }
            let result = match message.message {
                platform::WM_OPEN_SETTINGS => {
                    if let Err(error) = self.open_settings() {
                        eprintln!("Settings: {error:#}");
                    }
                    Ok(())
                }
                platform::WM_SETTINGS => {
                    self.settings_command(message.wParam as HWND, message.lParam as usize)
                }
                platform::WM_WALLPAPER => {
                    self.wallpapers
                        .media_event(message.wParam, message.lParam as u32);
                    self.wallpapers
                        .tick(&self.desktop, &self.config.wallpaper)?;
                    self.wallpaper_timer()
                }
                WM_TIMER if message.wParam == platform::TIMER_WALLPAPER => {
                    self.wallpapers.tick(&self.desktop, &self.config.wallpaper)
                }
                WM_EVENT => self.event(message.wParam as u32, window_id(message.lParam as HWND)),
                WM_ACTION | WM_HOTKEY => {
                    let index = if message.message == WM_HOTKEY {
                        message.wParam.checked_sub(1)
                    } else {
                        Some(message.wParam)
                    };
                    if let Some(binding) = index.and_then(|index| self.config.bindings.get(index)) {
                        let action = binding.action()?;
                        self.action(action)
                    } else {
                        Ok(())
                    }
                }
                WM_CONFIG => {
                    unsafe {
                        ensure!(
                            SetTimer(self.target, TIMER_CONFIG, 200, None) != 0,
                            "cannot debounce configuration changes"
                        );
                    }
                    Ok(())
                }
                WM_TIMER if message.wParam == TIMER_ANIMATION => self.animate(),
                WM_TIMER if message.wParam == TIMER_CONFIG => {
                    unsafe {
                        KillTimer(self.target, TIMER_CONFIG);
                    }
                    self.reload()
                }
                WM_TIMER if message.wParam == TIMER_CLOCK => {
                    self.renderer.paint(&self.desktop, &self.config)
                }
                WM_DISPLAYCHANGE | WM_SETTINGCHANGE | platform::WM_MONITORS => {
                    self.animations.clear();
                    self.refresh_monitors(true).and_then(|_| self.reflow())
                }
                WM_SURFACE => {
                    if message.wParam == usize::MAX {
                        self.renderer.invalidate_surface(message.lParam as HWND);
                        self.renderer.paint(&self.desktop, &self.config)
                    } else if message.wParam == usize::MAX - 1 {
                        self.refresh_monitors(true).and_then(|_| self.reflow())
                    } else if let Some((monitor, index)) = self.renderer.clicked_workspace(
                        message.lParam as HWND,
                        message.wParam,
                        self.config.general.workspace_count,
                    ) {
                        self.switch_workspace(&monitor, index)
                    } else {
                        Ok(())
                    }
                }
                _ => {
                    unsafe {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                    Ok(())
                }
            };
            self.wallpaper_errors();
            if let Err(error) = result {
                // Platform/render failures stop management and trigger journal restoration;
                // malformed config and failed user commands are handled at their boundaries.
                return Err(error);
            }
        }
        Ok(())
    }
}

impl Drop for App {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.target, TIMER_ANIMATION);
            KillTimer(self.target, TIMER_CONFIG);
            KillTimer(self.target, TIMER_CLOCK);
            KillTimer(self.target, platform::TIMER_WALLPAPER);
        }
    }
}
