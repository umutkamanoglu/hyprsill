use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::Instant,
};

use anyhow::{Context, Result, bail, ensure};
use hyprsill_core::*;
use hyprsill_render::{PanelAction, PanelKind, Renderer, Wallpapers};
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
struct Gesture {
    pending: Option<Rect>,
    id: WindowId,
    rect: Rect,
    x: i32,
    y: i32,
    resize: bool,
    left: bool,
    top: bool,
}

pub struct App {
    // Keyboard and visual resources disappear before the journal restores foreign windows.
    keyboard: Option<Keyboard>,
    pointer: platform::Pointer,
    gesture: Option<Gesture>,
    pending_focus: Option<WindowId>,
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
    targets: BTreeMap<WindowId, Rect>,
    dragging: Option<WindowId>,
    services: platform::DesktopServices,
    frame_clock: platform::FrameClock,
    icon_requests: BTreeSet<String>,
    palette_key: String,
    theme_seed: Option<[f32; 3]>,
    special_origins: BTreeMap<WindowId, ManagedWindow>,
    capture: Option<hyprsill_render::Capture>,
    quitting: bool,
}

impl App {
    pub fn enable_capture(&mut self, enabled: bool) {
        self.capture = enabled.then(|| hyprsill_render::Capture::new(self.target));
    }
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
            pointer: platform::Pointer::new(target)?,
            gesture: None,
            pending_focus: None,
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
            targets: BTreeMap::new(),
            dragging: None,
            services: platform::DesktopServices::new(target),
            frame_clock: platform::FrameClock::new(target)?,
            icon_requests: BTreeSet::new(),
            palette_key: String::new(),
            theme_seed: None,
            special_origins: BTreeMap::new(),
            capture: None,
            quitting: false,
        })
    }

    pub fn initialize(&mut self) -> Result<()> {
        self.services.request(platform::ServiceJob::Catalog);
        self.services.request(platform::ServiceJob::Status);
        self.refresh_monitors(true)?;
        for id in platform::enumerate_windows() {
            self.adopt(id);
        }
        self.foreground_changed(platform::foreground());
        self.reflow()?;
        self.refresh_theme();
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
        let mut point = POINT::default();
        let pointer = unsafe { GetCursorPos(&mut point) != 0 }.then_some((point.x, point.y));
        self.desktop
            .insert_at(window, layout, pointer, self.config.dwindle.smart_split);
    }

    fn remove(&mut self, id: WindowId, restore: bool) -> Result<()> {
        self.animations.remove(&id);
        self.targets.remove(&id);
        self.hidden.remove(&id);
        if self.dragging == Some(id) {
            self.dragging = None;
        }
        if self.gesture.as_ref().is_some_and(|g| g.id == id) {
            self.gesture = None;
            self.renderer.drop_hint(None)?;
        }
        self.desktop.remove(id);
        self.special_origins.remove(&id);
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

    fn desired_positions(&mut self) -> BTreeMap<WindowId, Rect> {
        let mut output = BTreeMap::new();
        for monitor in &self.desktop.monitors {
            let area = self
                .renderer
                .layout_area(monitor)
                .inset(monitor.scale(self.config.general.gap_outer));
            let Some(ws) = self
                .desktop
                .workspaces
                .get_mut(&(monitor.name.clone(), monitor.active_workspace))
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
            ws.tree.update_axes(
                area,
                gap,
                self.config.dwindle.preserve_split || self.config.dwindle.smart_split,
            );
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
        for window in self
            .desktop
            .windows
            .values()
            .filter(|w| w.workspace == 0 && self.desktop.visible(w) && !w.minimized)
        {
            output.insert(window.id, window.float_rect);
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
        self.pointer.configure(
            &self.config.input,
            self.desktop
                .windows
                .values()
                .filter(|w| self.desktop.visible(w) && !w.minimized && !w.fullscreen)
                .map(|w| w.id)
                .collect(),
        );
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
            if self.config.animation.enabled
                && !self.config.motion.reduced_motion
                && self.config.motion.window_ms > 0
            {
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
        let active = self.gesture.as_ref().is_some_and(|g| g.pending.is_some())
            || !self.animations.is_empty()
            || self.renderer.panels.animating(&self.config)
            || self.renderer.needs_frame(&self.config);
        self.frame_clock.configure(
            active,
            self.config.animation.fps,
            self.desktop
                .monitors
                .iter()
                .map(|m| m.name.clone())
                .collect(),
        );
        Ok(())
    }

    fn animate(&mut self) -> Result<()> {
        if let Some(g) = &mut self.gesture {
            if let Some(position) = g.pending.take() {
                platform::place_windows(&[(g.id, position)])?;
            }
        }
        if let Some((id, restore)) = self.renderer.panels.advance(&self.config) {
            if restore && platform::exists(id) {
                platform::focus(id);
            }
        }
        let duration = self.config.motion.window_ms.max(1) as f32;
        let mut finished = Vec::new();
        let mut positions = Vec::new();
        for (id, transition) in &mut self.animations {
            if !platform::exists(*id) {
                finished.push(*id);
                continue;
            }
            let t = (transition.start.elapsed().as_secs_f32() * 1000.0 / duration).min(1.0);
            let eased = self.config.motion.ease(t);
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
        self.renderer.paint(&self.desktop, &self.config)?;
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

    fn pointer_events(&mut self) -> Result<()> {
        for event in self.pointer.drain() {
            match event {
                platform::PointerEvent::Begin { id, x, y, resize } => {
                    if self.renderer.panels.visible() || self.settings.is_some() {
                        continue;
                    }
                    if let Some(rect) = platform::rect(id) {
                        platform::suppress_start_menu();
                        self.animations.remove(&id);
                        self.dragging = Some(id);
                        self.request_focus(id);
                        self.gesture = Some(Gesture {
                            pending: None,
                            id,
                            rect,
                            x,
                            y,
                            resize,
                            left: x < rect.x + rect.width / 2,
                            top: y < rect.y + rect.height / 2,
                        });
                    }
                }
                platform::PointerEvent::Move { x, y } => {
                    if let Some(g) = &mut self.gesture {
                        let dx = x - g.x;
                        let dy = y - g.y;
                        let mut rect = g.rect;
                        if g.resize {
                            if g.left {
                                let width = (rect.width - dx).max(160);
                                rect.x += rect.width - width;
                                rect.width = width;
                            } else {
                                rect.width = (rect.width + dx).max(160);
                            }
                            if g.top {
                                let height = (rect.height - dy).max(100);
                                rect.y += rect.height - height;
                                rect.height = height;
                            } else {
                                rect.height = (rect.height + dy).max(100);
                            }
                        } else {
                            rect.x += dx;
                            rect.y += dy;
                        }
                        g.pending = Some(rect);
                        let hint = if !g.resize {
                            self.desktop
                                .windows
                                .values()
                                .filter(|w| w.id != g.id && self.desktop.visible(w) && !w.floating)
                                .find_map(|w| {
                                    self.targets
                                        .get(&w.id)
                                        .filter(|r| {
                                            x >= r.x
                                                && x < r.x + r.width
                                                && y >= r.y
                                                && y < r.y + r.height
                                        })
                                        .copied()
                                })
                        } else {
                            None
                        };
                        self.renderer.drop_hint(hint)?;
                    }
                }
                platform::PointerEvent::End { x, y } => {
                    if let Some(g) = self.gesture.take() {
                        if let Some(position) = g.pending {
                            platform::place_windows(&[(g.id, position)])?;
                        }
                        self.dragging = None;
                        self.renderer.drop_hint(None)?;
                        if let Some(w) = self.desktop.windows.get(&g.id).cloned() {
                            if w.floating || g.resize {
                                if let Some(window) = self.desktop.windows.get_mut(&g.id) {
                                    window.floating = true;
                                    window.float_rect = platform::rect(g.id).unwrap_or(g.rect);
                                }
                            } else if let Some(other) = self
                                .desktop
                                .windows
                                .values()
                                .find(|w| {
                                    w.id != g.id
                                        && self.desktop.visible(w)
                                        && !w.floating
                                        && self.targets.get(&w.id).is_some_and(|r| {
                                            x >= r.x
                                                && x < r.x + r.width
                                                && y >= r.y
                                                && y < r.y + r.height
                                        })
                                })
                                .cloned()
                            {
                                if w.monitor == other.monitor && w.workspace == other.workspace {
                                    if let Some(ws) = self
                                        .desktop
                                        .workspaces
                                        .get_mut(&(w.monitor.clone(), w.workspace))
                                    {
                                        ws.tree.swap(g.id, other.id);
                                        let a = ws.order.iter().position(|id| *id == g.id);
                                        let b = ws.order.iter().position(|id| *id == other.id);
                                        if let (Some(a), Some(b)) = (a, b) {
                                            ws.order.swap(a, b);
                                        }
                                    }
                                } else {
                                    self.relocate(g.id, other.monitor, other.workspace);
                                }
                            } else if let Some(m) = self
                                .desktop
                                .monitors
                                .iter()
                                .find(|m| {
                                    x >= m.bounds.x
                                        && x < m.bounds.x + m.bounds.width
                                        && y >= m.bounds.y
                                        && y < m.bounds.y + m.bounds.height
                                })
                                .cloned()
                            {
                                if m.name != w.monitor {
                                    self.relocate(g.id, m.name, m.active_workspace);
                                }
                            }
                        }
                        self.targets.remove(&g.id);
                        self.reflow()?;
                    }
                }
                platform::PointerEvent::Hover(id) => {
                    self.pending_focus = None;
                    unsafe {
                        KillTimer(self.target, platform::TIMER_FOCUS);
                    }
                    if self.config.input.follow_mouse
                        && self.gesture.is_none()
                        && !self.renderer.panels.visible()
                        && self.settings.is_none()
                        && self
                            .desktop
                            .windows
                            .get(&id)
                            .is_some_and(|w| self.desktop.visible(w) && !w.minimized)
                        && self.desktop.focused != Some(id)
                    {
                        self.pending_focus = Some(id);
                        unsafe {
                            SetTimer(
                                self.target,
                                platform::TIMER_FOCUS,
                                self.config.input.focus_delay_ms.max(1),
                                None,
                            );
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn refresh_theme(&mut self) {
        let monitor = self
            .desktop
            .monitors
            .iter()
            .find(|m| m.name == self.config.theme.source_monitor)
            .or(self.desktop.monitors.first());
        let source = monitor.map(|m| self.config.wallpaper.source(&m.name));
        let path = if self.config.wallpaper.enabled {
            monitor
                .and_then(|m| self.wallpapers.palette_path(&m.name))
                .or_else(|| {
                    source.as_ref().map(|s| {
                        if s.mode == WallpaperMode::Slideshow {
                            s.images.first().cloned().unwrap_or_default()
                        } else {
                            s.path.clone()
                        }
                    })
                })
                .unwrap_or_default()
        } else {
            platform::desktop_wallpaper().unwrap_or_default()
        };
        let key = format!(
            "palette:{path}:{}",
            source.as_ref().map(|s| s.color.as_str()).unwrap_or("")
        );
        if key != self.palette_key {
            self.palette_key = key.clone();
            self.theme_seed = source.as_ref().and_then(|s| parse_color(&s.color).ok());
            if !path.is_empty() {
                let path = if std::path::Path::new(&path).is_absolute() {
                    PathBuf::from(path)
                } else {
                    self.config_path
                        .parent()
                        .unwrap_or(std::path::Path::new("."))
                        .join(path)
                };
                self.services.request(platform::ServiceJob::Asset {
                    key,
                    path: path.to_string_lossy().into_owned(),
                    thumbnail: true,
                });
            }
        }
        self.renderer.set_theme(&self.config, self.theme_seed);
        hyprsill_ui::set_theme(self.renderer.theme.clone());
        if let Some(settings) = &self.settings {
            settings.invalidate_theme();
        }
    }

    fn open_panel(&mut self, kind: PanelKind) -> Result<()> {
        if let Some(capture) = &mut self.capture {
            capture.close();
        }
        let Some(monitor) = self
            .desktop
            .monitors
            .iter()
            .find(|m| m.name == self.desktop.active_monitor)
            .or(self.desktop.monitors.first())
            .cloned()
        else {
            return Ok(());
        };
        self.services.request(platform::ServiceJob::Status);
        self.renderer.panels.open(
            kind,
            &self.renderer.gpu,
            self.target,
            &monitor,
            &self.desktop,
            &self.config,
        )?;
        self.renderer.panels.capture_notice = if kind == PanelKind::Overview {
            if let Some(capture) = &mut self.capture {
                let ids: Vec<_> = self
                    .desktop
                    .windows
                    .values()
                    .filter(|w| !w.minimized)
                    .map(|w| w.id)
                    .take(6)
                    .collect();
                match capture.open(&self.renderer.gpu, &ids) {
                    Ok(()) => "Deneysel canlı önizleme • Windows yakalama göstergesi açık".into(),
                    Err(error) => format!("Önizleme kullanılamıyor: {error}"),
                }
            } else {
                "Canlı önizleme için --experimental-capture ile başlatın".into()
            }
        } else {
            String::new()
        };
        self.renderer.panels.capture_dirty();
        self.renderer
            .panels
            .paint(&self.renderer.gpu, &self.config)?;
        self.panel_assets();
        unsafe {
            SetTimer(self.target, platform::TIMER_STATUS, 2000, None);
        }
        self.update_animation_timer()
    }

    fn panel_assets(&mut self) {
        for (key, path) in self.renderer.panels.requested_icons() {
            if self.icon_requests.insert(key.clone()) {
                self.services.request(platform::ServiceJob::Asset {
                    key,
                    path,
                    thumbnail: false,
                });
            }
        }
    }

    fn services_result(&mut self) -> Result<()> {
        for result in self.services.drain() {
            match result {
                platform::ServiceResult::Catalog(entries) => {
                    self.renderer.panels.set_catalog(entries)
                }
                platform::ServiceResult::Status(status) => self.renderer.panels.set_status(status),
                platform::ServiceResult::Asset { key, image } => {
                    self.icon_requests.remove(&key);
                    if key == self.palette_key {
                        self.theme_seed = platform::palette_seed(&image);
                        self.renderer.set_theme(&self.config, self.theme_seed);
                        hyprsill_ui::set_theme(self.renderer.theme.clone());
                        if let Some(settings) = &self.settings {
                            settings.invalidate_theme();
                        }
                    } else if !key.starts_with("palette:") {
                        self.renderer
                            .panels
                            .set_icon(&self.renderer.gpu, key, &image)?;
                    }
                }
                platform::ServiceResult::Launched(id) => self.renderer.panels.record(id),
                platform::ServiceResult::Error(error) => self.renderer.panels.notice(error),
            }
        }
        self.renderer.paint(&self.desktop, &self.config)?;
        self.panel_assets();
        Ok(())
    }

    fn panel_event(&mut self, sender: HWND, encoded: u64) -> Result<()> {
        let action = self.renderer.panels.event(sender, encoded);
        match action {
            PanelAction::Close => {
                let restore = !self.renderer.panels.lost_focus();
                self.renderer
                    .panels
                    .close(&self.renderer.gpu, &self.config, restore)?;
            }
            PanelAction::Launch(entry) => {
                self.services.request(platform::ServiceJob::Launch(entry));
                self.renderer
                    .panels
                    .close(&self.renderer.gpu, &self.config, false)?;
            }
            PanelAction::Focus(id) => {
                self.renderer
                    .panels
                    .close(&self.renderer.gpu, &self.config, false)?;
                if let Some(w) = self.desktop.windows.get(&id).cloned() {
                    if w.workspace == 0 {
                        self.desktop.special_monitor = Some(w.monitor.clone());
                        self.reflow()?;
                        self.request_focus(id);
                    } else {
                        self.activate_workspace(&w.monitor, w.workspace, Some(id))?;
                    }
                }
            }
            PanelAction::Settings => {
                self.renderer
                    .panels
                    .close(&self.renderer.gpu, &self.config, false)?;
                self.open_settings()?;
            }
            PanelAction::Volume(value) => {
                self.services.request(platform::ServiceJob::Volume(value))
            }
            PanelAction::Mute(value) => self.services.request(platform::ServiceJob::Mute(value)),
            PanelAction::Wallpaper => {
                self.config.wallpaper.paused = !self.config.wallpaper.paused;
                self.wallpapers
                    .tick(&self.desktop, &self.config.wallpaper)?;
                self.renderer.panels.capture_dirty();
            }
            _ => {}
        }
        self.renderer.paint(&self.desktop, &self.config)?;
        self.panel_assets();
        self.update_animation_timer()
    }

    fn toggle_special(&mut self) -> Result<()> {
        if self.desktop.special_monitor.is_some() {
            self.desktop.special_monitor = None;
        } else {
            let name = self.desktop.active_monitor.clone();
            let ids: Vec<_> = self
                .desktop
                .windows
                .values()
                .filter(|w| w.workspace == 0)
                .map(|w| w.id)
                .collect();
            for id in ids {
                self.relocate(id, name.clone(), 0);
            }
            self.desktop.special_monitor = Some(name);
        }
        self.reflow()?;
        if let Some(id) = self
            .desktop
            .windows
            .values()
            .find(|w| w.workspace == 0 && self.desktop.visible(w))
            .map(|w| w.id)
        {
            self.request_focus(id);
        } else if let Some(monitor) = self
            .desktop
            .monitors
            .iter()
            .find(|m| m.name == self.desktop.active_monitor)
            .cloned()
        {
            self.activate_workspace(&monitor.name, monitor.active_workspace, None)?;
        }
        Ok(())
    }

    fn send_special(&mut self) -> Result<()> {
        let Some(id) = self.desktop.focused else {
            return Ok(());
        };
        let Some(window) = self.desktop.windows.get(&id).cloned() else {
            return Ok(());
        };
        if window.workspace == 0 {
            if let Some(saved) = self.special_origins.remove(&id) {
                let monitor = if self
                    .desktop
                    .monitors
                    .iter()
                    .any(|m| m.name == saved.monitor)
                {
                    saved.monitor.clone()
                } else {
                    self.desktop.active_monitor.clone()
                };
                self.relocate(
                    id,
                    monitor,
                    saved
                        .workspace
                        .min(self.config.general.workspace_count)
                        .max(1),
                );
                if let Some(w) = self.desktop.windows.get_mut(&id) {
                    w.floating = saved.floating;
                    w.fullscreen = saved.fullscreen;
                    w.float_rect = saved.float_rect;
                }
            }
        } else {
            self.special_origins.insert(id, window.clone());
            self.relocate(id, window.monitor.clone(), 0);
            if let Some(monitor) = self
                .desktop
                .monitors
                .iter()
                .find(|m| m.name == window.monitor)
            {
                let area = self.renderer.layout_area(monitor);
                if let Some(w) = self.desktop.windows.get_mut(&id) {
                    w.floating = true;
                    w.fullscreen = false;
                    w.float_rect = Rect {
                        x: area.x + area.width / 8,
                        y: area.y + area.height / 8,
                        width: area.width * 3 / 4,
                        height: area.height * 3 / 4,
                    };
                }
            }
            self.desktop.special_monitor = Some(window.monitor);
        }
        self.reflow()
    }

    fn action(&mut self, action: Action) -> Result<()> {
        let focused = self.desktop.focused;
        match action {
            Action::Launcher => return self.open_panel(PanelKind::Launcher),
            Action::Controls => return self.open_panel(PanelKind::Controls),
            Action::Overview => return self.open_panel(PanelKind::Overview),
            Action::ToggleSpecial => return self.toggle_special(),
            Action::SendSpecial => return self.send_special(),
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
        self.refresh_theme();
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
                platform::WM_CAPTURE => {
                    if self.renderer.panels.visible() {
                        if let Some(capture) = &mut self.capture {
                            for (id, image) in capture.frames(&self.renderer.gpu, message.wParam) {
                                self.renderer.panels.previews.insert(id, image);
                            }
                            self.renderer.panels.capture_dirty();
                            self.renderer
                                .panels
                                .paint(&self.renderer.gpu, &self.config)?;
                        }
                    }
                    Ok(())
                }
                platform::WM_DIALOG_RESULT => {
                    hyprsill_ui::complete_dialogs();
                    Ok(())
                }
                platform::WM_POINTER => self.pointer_events(),
                WM_TIMER if message.wParam == platform::TIMER_FOCUS => {
                    unsafe {
                        KillTimer(self.target, platform::TIMER_FOCUS);
                    }
                    if let Some(id) = self.pending_focus.take() {
                        self.request_focus(id);
                        self.renderer.paint(&self.desktop, &self.config)?;
                    }
                    Ok(())
                }
                platform::WM_SERVICE => self.services_result(),
                platform::WM_PANEL => {
                    self.panel_event(message.wParam as HWND, message.lParam as u64)
                }
                platform::WM_FRAME => {
                    self.frame_clock.acknowledge();
                    self.animate()
                }
                WM_TIMER if message.wParam == platform::TIMER_STATUS => {
                    if self.renderer.panels.visible() {
                        self.services.request(platform::ServiceJob::Status);
                    } else {
                        unsafe {
                            KillTimer(self.target, platform::TIMER_STATUS);
                        }
                    }
                    Ok(())
                }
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
                    self.wallpapers
                        .tick(&self.desktop, &self.config.wallpaper)?;
                    self.refresh_theme();
                    self.renderer.paint(&self.desktop, &self.config)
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
                    self.refresh_monitors(true)?;
                    self.refresh_theme();
                    self.reflow()
                }
                WM_SURFACE => {
                    if message.wParam == usize::MAX {
                        self.renderer.invalidate_surface(message.lParam as HWND);
                        self.renderer.paint(&self.desktop, &self.config)
                    } else if message.wParam == usize::MAX - 1 {
                        self.refresh_monitors(true).and_then(|_| self.reflow())
                    } else if matches!(message.wParam,v if v==usize::MAX-2||v==usize::MAX-3) {
                        if let Some(name) = self.renderer.bar_monitor(message.lParam as HWND) {
                            if let Some(m) = self.desktop.monitors.iter().find(|m| m.name == name) {
                                let count = self.config.general.workspace_count;
                                let index = if message.wParam == usize::MAX - 2 {
                                    if m.active_workspace == 1 {
                                        count
                                    } else {
                                        m.active_workspace - 1
                                    }
                                } else {
                                    m.active_workspace % count + 1
                                };
                                self.switch_workspace(&name, index)?;
                            }
                        }
                        Ok(())
                    } else if let Some(kind) = self
                        .renderer
                        .bar_panel(message.lParam as HWND, message.wParam)
                    {
                        if let Some(name) = self.renderer.bar_monitor(message.lParam as HWND) {
                            self.desktop.active_monitor = name;
                        }
                        self.open_panel(kind)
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
            if !self.renderer.panels.visible() {
                if let Some(capture) = &mut self.capture {
                    capture.close();
                }
            }
            self.update_animation_timer()?;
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
        if let Some(capture) = &mut self.capture {
            capture.close();
        }
        self.frame_clock
            .configure(false, self.config.animation.fps, Vec::new());
        unsafe {
            KillTimer(self.target, TIMER_ANIMATION);
            KillTimer(self.target, TIMER_CONFIG);
            KillTimer(self.target, TIMER_CLOCK);
            KillTimer(self.target, platform::TIMER_WALLPAPER);
            KillTimer(self.target, platform::TIMER_FOCUS);
            KillTimer(self.target, platform::TIMER_STATUS);
        }
    }
}
