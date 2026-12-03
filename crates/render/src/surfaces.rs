use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
    ptr::{null, null_mut},
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};

use anyhow::{Result, bail, ensure};
use hyprsill_core::{Config, Desktop, Monitor, Rect, ThemeTokens, WindowId};
use hyprsill_windows::{WM_SURFACE, frame_insets, handle, last_error, rect, wide};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    System::{LibraryLoader::*, Registry::*, SystemInformation::GetLocalTime},
    UI::{Accessibility::*, Shell::*, WindowsAndMessaging::*},
};

use crate::gpu::{Canvas, Gpu, box_rect, color, icon, rounded, text};

const APPBAR_MESSAGE: u32 = WM_APP + 17;
pub const SURFACE_REPAINT: usize = usize::MAX;
pub const SURFACE_APPBAR: usize = usize::MAX - 1;
static CONTROL: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn surface_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let target = CONTROL.load(Ordering::Relaxed) as HWND;
    match message {
        WM_MOUSEWHEEL => {
            if !target.is_null() {
                unsafe {
                    PostMessageW(
                        target,
                        WM_SURFACE,
                        if (w >> 16) as i16 > 0 {
                            usize::MAX - 2
                        } else {
                            usize::MAX - 3
                        },
                        hwnd as isize,
                    );
                }
            }
            0
        }
        WM_RBUTTONUP => {
            if !target.is_null() {
                unsafe {
                    PostMessageW(target, hyprsill_windows::WM_OPEN_SETTINGS, 0, 0);
                }
            }
            0
        }
        WM_NCHITTEST => {
            if unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } == 1 {
                HTCLIENT as isize
            } else {
                HTTRANSPARENT as isize
            }
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            unsafe {
                ValidateRect(hwnd, null());
                if !target.is_null() {
                    PostMessageW(target, WM_SURFACE, SURFACE_REPAINT, hwnd as isize);
                }
            }
            0
        }
        WM_LBUTTONUP => {
            unsafe {
                if !target.is_null() {
                    PostMessageW(
                        target,
                        WM_SURFACE,
                        (l as i16).max(0) as usize,
                        hwnd as isize,
                    );
                }
            }
            0
        }
        APPBAR_MESSAGE if w as u32 == ABN_POSCHANGED => {
            unsafe {
                if !target.is_null() {
                    PostMessageW(target, WM_SURFACE, SURFACE_APPBAR, hwnd as isize);
                }
            }
            0
        }
        WM_DPICHANGED => {
            unsafe {
                if !target.is_null() {
                    PostMessageW(target, WM_DISPLAYCHANGE, 0, 0);
                }
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
}

struct SurfaceWindow {
    hwnd: HWND,
    appbar: bool,
    reserved: Cell<Option<Rect>>,
}
impl SurfaceWindow {
    fn new(bar: bool) -> Result<Self> {
        unsafe {
            let class = wide("Hyprsill.Surface.v1");
            let instance = GetModuleHandleW(null());
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_NOREDIRECTIONBITMAP
                    | if bar {
                        WS_EX_TOPMOST
                    } else {
                        WS_EX_TRANSPARENT
                    },
                class.as_ptr(),
                wide("Hyprsill").as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                bail!(last_error("create visual surface"));
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, if bar { 1 } else { 0 });
            let mut window = Self {
                hwnd,
                appbar: false,
                reserved: Cell::new(None),
            };
            if bar {
                let mut data = APPBARDATA {
                    cbSize: size_of::<APPBARDATA>() as u32,
                    hWnd: hwnd,
                    uCallbackMessage: APPBAR_MESSAGE,
                    ..Default::default()
                };
                window.appbar = SHAppBarMessage(ABM_NEW, &mut data) != 0;
                if !window.appbar {
                    eprintln!(
                        "AppBar registration unavailable; reserving space inside Hyprsill only"
                    );
                }
            }
            Ok(window)
        }
    }

    fn reserve(&self, monitor: &Monitor, height: i32) -> Rect {
        let mut position = Rect {
            x: monitor.work.x,
            y: monitor.work.y,
            width: monitor.work.width,
            height,
        };
        if self.appbar {
            unsafe {
                let mut data = APPBARDATA {
                    cbSize: size_of::<APPBARDATA>() as u32,
                    hWnd: self.hwnd,
                    uEdge: ABE_TOP,
                    rc: hyprsill_windows::to_win_rect(monitor.bounds),
                    ..Default::default()
                };
                SHAppBarMessage(ABM_QUERYPOS, &mut data);
                data.rc.bottom = data.rc.top + height;
                let proposed = hyprsill_windows::from_win_rect(data.rc);
                if self.reserved.get() != Some(proposed) {
                    SHAppBarMessage(ABM_SETPOS, &mut data);
                    self.reserved
                        .set(Some(hyprsill_windows::from_win_rect(data.rc)));
                }
                position = hyprsill_windows::from_win_rect(data.rc);
            }
        }
        position
    }
}
impl Drop for SurfaceWindow {
    fn drop(&mut self) {
        unsafe {
            if self.appbar {
                let mut data = APPBARDATA {
                    cbSize: size_of::<APPBARDATA>() as u32,
                    hWnd: self.hwnd,
                    ..Default::default()
                };
                SHAppBarMessage(ABM_REMOVE, &mut data);
            }
            DestroyWindow(self.hwnd);
        }
    }
}

struct BarSurface {
    indicator: Option<Canvas>,
    indicator_from: f32,
    indicator_to: f32,
    indicator_start: Instant,
    canvas: Canvas,
    window: SurfaceWindow,
    position: Rect,
    dpi: u32,
    blur: bool,
    last_text: String,
    shown: bool,
}
struct Decoration {
    focus_from: f32,
    focus_to: f32,
    focus_start: Instant,
    canvas: Canvas,
    window: SurfaceWindow,
    active: bool,
    dirty: bool,
    position: Option<Rect>,
    margin: i32,
}

pub struct Renderer {
    hint: Option<(Canvas, SurfaceWindow, Rect)>,
    bars: BTreeMap<String, BarSurface>,
    decorations: BTreeMap<WindowId, Decoration>,
    pub gpu: Gpu,
    pub panels: crate::ShellPanels,
    pub theme: ThemeTokens,
    dirty: bool,
}

impl Renderer {
    pub fn new(control: HWND) -> Result<Self> {
        CONTROL.store(control as usize, Ordering::Relaxed);
        unsafe {
            let class = wide("Hyprsill.Surface.v1");
            let value = WNDCLASSW {
                lpfnWndProc: Some(surface_proc),
                hInstance: GetModuleHandleW(null()),
                lpszClassName: class.as_ptr(),
                ..Default::default()
            };
            ensure!(
                RegisterClassW(&value) != 0,
                "cannot register visual window class"
            );
        }
        let gpu = Gpu::new()?;
        let theme = ThemeTokens::resolve(&Config::default(), None);
        let panels = crate::ShellPanels::new(control, theme.clone())?;
        Ok(Self {
            hint: None,
            panels,
            theme,
            bars: BTreeMap::new(),
            decorations: BTreeMap::new(),
            gpu,
            dirty: true,
        })
    }

    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub fn set_theme(&mut self, config: &Config, seed: Option<[f32; 3]>) {
        let theme = ThemeTokens::resolve(config, seed);
        if self.theme != theme {
            self.theme = theme.clone();
            self.panels.set_theme(theme);
            self.dirty = true;
        }
    }
    pub fn needs_frame(&self, config: &Config) -> bool {
        config.animation.enabled
            && !config.motion.reduced_motion
            && self
                .decorations
                .values()
                .any(|d| d.focus_from != d.focus_to)
    }
    pub fn drop_hint(&mut self, position: Option<Rect>) -> Result<()> {
        let Some(position) = position else {
            self.hint.take();
            return Ok(());
        };
        if self.hint.as_ref().is_some_and(|(_, _, r)| *r == position) {
            return Ok(());
        }
        if self.hint.is_none() {
            let window = SurfaceWindow::new(false)?;
            let canvas = self.gpu.surface(
                windows::Win32::Foundation::HWND(window.hwnd),
                position.width,
                position.height,
            )?;
            self.hint = Some((canvas, window, position));
        }
        let (canvas, window, saved) = self.hint.as_mut().unwrap();
        canvas.resize(&self.gpu, position.width, position.height)?;
        self.gpu.draw(canvas, |context| {
            unsafe {
                let brush = context.CreateSolidColorBrush(&color(self.theme.accent, 0.9), None)?;
                context.DrawRectangle(
                    &box_rect(
                        2.0,
                        2.0,
                        position.width as f32 - 4.0,
                        position.height as f32 - 4.0,
                    ),
                    &brush,
                    3.0,
                    None,
                );
            }
            Ok(())
        })?;
        unsafe {
            let outer = CreateRectRgn(0, 0, position.width, position.height);
            let inner = CreateRectRgn(5, 5, position.width - 5, position.height - 5);
            if !outer.is_null() && !inner.is_null() {
                CombineRgn(outer, outer, inner, RGN_DIFF);
                if SetWindowRgn(window.hwnd, outer, 0) == 0 {
                    DeleteObject(outer);
                }
            } else if !outer.is_null() {
                DeleteObject(outer);
            }
            if !inner.is_null() {
                DeleteObject(inner);
            }
            SetWindowPos(
                window.hwnd,
                HWND_TOPMOST,
                position.x,
                position.y,
                position.width,
                position.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        *saved = position;
        self.gpu.commit()
    }

    pub fn bar_panel(&self, hwnd: HWND, x: usize) -> Option<crate::PanelKind> {
        let bar = self.bars.values().find(|b| b.window.hwnd == hwnd)?;
        let scale = bar.dpi as f32 / 96.0;
        if (x as f32) < 48.0 * scale {
            Some(crate::PanelKind::Launcher)
        } else if (x as f32) > bar.position.width as f32 - 150.0 * scale {
            Some(crate::PanelKind::Controls)
        } else {
            None
        }
    }
    pub fn bar_monitor(&self, hwnd: HWND) -> Option<String> {
        self.bars
            .iter()
            .find(|(_, b)| b.window.hwnd == hwnd)
            .map(|(name, _)| name.clone())
    }

    pub fn invalidate_surface(&mut self, hwnd: HWND) {
        if let Some(bar) = self.bars.values_mut().find(|bar| bar.window.hwnd == hwnd) {
            bar.last_text.clear();
        } else if let Some(decoration) = self
            .decorations
            .values_mut()
            .find(|decoration| decoration.window.hwnd == hwnd)
        {
            decoration.dirty = true;
        }
    }

    pub fn sync_monitors(&mut self, monitors: &[Monitor], config: &Config) -> Result<()> {
        self.bars
            .retain(|name, _| config.bar.enabled && monitors.iter().any(|m| m.name == *name));
        if !config.bar.enabled {
            self.dirty = true;
            return Ok(());
        }
        for monitor in monitors {
            if !self.bars.contains_key(&monitor.name) {
                let window = SurfaceWindow::new(true)?;
                let position = window.reserve(
                    monitor,
                    monitor.scale(
                        config.bar.height
                            + if config.bar.floating {
                                2 * config.bar.margin
                            } else {
                                0
                            },
                    ),
                );
                let canvas = self.gpu.surface(
                    windows::Win32::Foundation::HWND(window.hwnd),
                    position.width,
                    position.height,
                )?;
                self.bars.insert(
                    monitor.name.clone(),
                    BarSurface {
                        indicator: None,
                        indicator_from: 0.0,
                        indicator_to: 0.0,
                        indicator_start: Instant::now(),
                        canvas,
                        window,
                        position,
                        dpi: monitor.dpi,
                        blur: false,
                        last_text: String::new(),
                        shown: false,
                    },
                );
            }
            let bar = self.bars.get_mut(&monitor.name).unwrap();
            bar.position = bar.window.reserve(
                monitor,
                monitor.scale(
                    config.bar.height
                        + if config.bar.floating {
                            2 * config.bar.margin
                        } else {
                            0
                        },
                ),
            );
            if config.bar.floating {
                bar.position = bar.position.inset(monitor.scale(config.bar.margin));
            }
            bar.dpi = monitor.dpi;
            bar.blur =
                config.appearance.blur && enable_backdrop(bar.window.hwnd, config.appearance.blur);
            if !config.appearance.blur {
                enable_backdrop(bar.window.hwnd, false);
            }
            bar.canvas
                .resize(&self.gpu, bar.position.width, bar.position.height)?;
            unsafe {
                SetWindowPos(
                    bar.window.hwnd,
                    HWND_TOPMOST,
                    bar.position.x,
                    bar.position.y,
                    bar.position.width,
                    bar.position.height,
                    SWP_NOACTIVATE,
                );
            }
        }
        self.dirty = true;
        Ok(())
    }

    pub fn layout_area(&self, monitor: &Monitor) -> Rect {
        let mut area = monitor.work;
        if let Some(bar) = self.bars.get(&monitor.name) {
            let bottom = bar
                .window
                .reserved
                .get()
                .map(|r| r.y + r.height)
                .unwrap_or(bar.position.y + bar.position.height);
            if bottom > area.y && bar.position.y < area.y + area.height {
                let offset = (bottom - area.y).min((area.height - 1).max(0));
                area.y += offset;
                area.height -= offset;
            }
        }
        area
    }

    pub fn clicked_workspace(&self, hwnd: HWND, x: usize, count: u8) -> Option<(String, u8)> {
        let (name, bar) = self.bars.iter().find(|(_, bar)| bar.window.hwnd == hwnd)?;
        let scale = bar.dpi as f32 / 96.0;
        let index = ((x as f32 - 56.0 * scale) / (28.0 * scale)).floor() as i32;
        (x as f32 >= 56.0 * scale && index >= 0 && index < count as i32)
            .then(|| (name.clone(), index as u8 + 1))
    }

    pub fn paint(&mut self, desktop: &Desktop, config: &Config) -> Result<()> {
        let background = self.theme.background;
        let foreground = self.theme.foreground;
        let active_color = self.theme.accent;
        let inactive_color = self.theme.outline;
        let mut clock = SYSTEMTIME::default();
        unsafe {
            GetLocalTime(&mut clock);
        }
        let clock = format!("{:02}:{:02}", clock.wHour, clock.wMinute);
        let mut changed = false;
        for monitor in &desktop.monitors {
            let Some(bar) = self.bars.get_mut(&monitor.name) else {
                continue;
            };
            let fullscreen = desktop.windows.values().any(|w| {
                w.monitor == monitor.name && w.fullscreen && desktop.visible(w) && !w.minimized
            });
            let shown = !fullscreen;
            if bar.shown != shown {
                unsafe {
                    ShowWindow(
                        bar.window.hwnd,
                        if fullscreen {
                            SW_HIDE
                        } else {
                            SW_SHOWNOACTIVATE
                        },
                    );
                }
                bar.shown = shown;
            }
            if fullscreen {
                continue;
            }
            let title = desktop
                .focused
                .and_then(|id| desktop.windows.get(&id))
                .filter(|w| w.monitor == monitor.name)
                .map(|w| w.title.as_str())
                .unwrap_or("hyprsill");
            let occupied: BTreeSet<u8> = desktop
                .windows
                .values()
                .filter(|w| w.monitor == monitor.name)
                .map(|w| w.workspace)
                .collect();
            let key = format!(
                "{}|{}|{}|{:?}",
                monitor.active_workspace, title, clock, occupied
            );
            if !self.dirty && key == bar.last_text {
                continue;
            }
            let scale = monitor.dpi as f32 / 96.0;
            let format = self
                .gpu
                .text_format(&config.bar.font, config.bar.font_size * scale)?;
            let width = bar.position.width as f32;
            let height = bar.position.height as f32;
            let indicator_x = (56.0 + (monitor.active_workspace - 1) as f32 * 28.0) * scale;
            let fresh = bar.indicator.is_none();
            if fresh {
                bar.indicator = Some(bar.canvas.node(
                    &self.gpu,
                    (26.0 * scale) as i32,
                    bar.position.height,
                )?);
                bar.indicator_from = indicator_x;
                bar.indicator_to = indicator_x;
            }
            let indicator = bar.indicator.as_mut().unwrap();
            indicator.resize(&self.gpu, (26.0 * scale) as i32, bar.position.height)?;
            self.gpu.draw(indicator, |context| {
                rounded(
                    context,
                    box_rect(0.0, 5.0 * scale, 24.0 * scale, height - 10.0 * scale),
                    8.0 * scale,
                    active_color,
                    0.12,
                )?;
                rounded(
                    context,
                    box_rect(4.0 * scale, height - 5.0 * scale, 16.0 * scale, 2.0 * scale),
                    scale,
                    active_color,
                    1.0,
                )
            })?;
            if bar.indicator_to != indicator_x || fresh {
                let duration = config.motion.workspace_ms.max(1) as f32;
                let t = config.motion.ease(
                    (bar.indicator_start.elapsed().as_secs_f32() * 1000.0 / duration).min(1.0),
                );
                let from = bar.indicator_from + (bar.indicator_to - bar.indicator_from) * t;
                indicator.offset(indicator_x, 0.0)?;
                if config.animation.enabled && !config.motion.reduced_motion && !fresh {
                    indicator.animate_x(
                        &self.gpu,
                        from,
                        indicator_x,
                        config.motion.workspace_ms,
                        &config.motion,
                    )?;
                }
                bar.indicator_from = from;
                bar.indicator_to = indicator_x;
                bar.indicator_start = Instant::now();
            }
            self.gpu.draw(&bar.canvas, |context| {
                rounded(
                    context,
                    box_rect(0.0, 0.0, width, height),
                    if config.bar.floating {
                        self.theme.radius * scale
                    } else {
                        0.0
                    },
                    background,
                    if bar.blur { self.theme.opacity } else { 1.0 },
                )?;
                icon(
                    context,
                    "search",
                    17.0 * scale,
                    (height - 18.0 * scale) / 2.0,
                    18.0 * scale,
                    active_color,
                )?;
                for index in 1..=config.general.workspace_count {
                    let x = (56.0 + (index - 1) as f32 * 28.0) * scale;
                    let rgb = if index == monitor.active_workspace {
                        active_color
                    } else if occupied.contains(&index) {
                        foreground
                    } else {
                        inactive_color
                    };
                    text(
                        context,
                        &format,
                        &index.to_string(),
                        box_rect(x + 4.0 * scale, 0.0, 24.0 * scale, height),
                        rgb,
                    )?;
                }
                let title_x = (68.0 + config.general.workspace_count as f32 * 28.0) * scale;
                unsafe {
                    format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                }
                text(
                    context,
                    &format,
                    title,
                    box_rect(
                        title_x,
                        0.0,
                        (width - title_x - 180.0 * scale).max(0.0),
                        height,
                    ),
                    foreground,
                )?;
                unsafe {
                    format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
                }
                icon(
                    context,
                    "volume",
                    width - 130.0 * scale,
                    (height - 18.0 * scale) / 2.0,
                    18.0 * scale,
                    foreground,
                )?;
                icon(
                    context,
                    "settings",
                    width - 99.0 * scale,
                    (height - 18.0 * scale) / 2.0,
                    18.0 * scale,
                    foreground,
                )?;
                text(
                    context,
                    &format,
                    &clock,
                    box_rect((width - 66.0 * scale).max(0.0), 0.0, 62.0 * scale, height),
                    foreground,
                )?;
                Ok(())
            })?;
            bar.last_text = key;
            changed = true;
        }
        let decorated: BTreeSet<_> = desktop
            .windows
            .values()
            .filter(|w| {
                desktop.visible(w)
                    && !w.minimized
                    && !w.fullscreen
                    && (config.appearance.border_width > 0 || config.appearance.shadow_size > 0)
            })
            .map(|w| w.id)
            .collect();
        let previous_count = self.decorations.len();
        self.decorations.retain(|id, _| decorated.contains(id));
        changed |= previous_count != self.decorations.len();
        for id in decorated {
            let Some(window) = desktop.windows.get(&id) else {
                continue;
            };
            let Some(monitor) = desktop.monitors.iter().find(|m| m.name == window.monitor) else {
                continue;
            };
            let Some(outer) = rect(id) else {
                continue;
            };
            let (left, top, right, bottom) = frame_insets(id);
            let visible = Rect {
                x: outer.x + left,
                y: outer.y + top,
                width: (outer.width - left - right).max(1),
                height: (outer.height - top - bottom).max(1),
            };
            let border = monitor.scale(config.appearance.border_width);
            let shadow = monitor.scale(config.appearance.shadow_size);
            let margin = border + shadow;
            let width = visible.width + 2 * margin;
            let height = visible.height + 2 * margin;
            let active = desktop.focused == Some(id);
            let mut redraw = self.dirty;
            if !self.decorations.contains_key(&id) {
                let window = SurfaceWindow::new(false)?;
                let canvas = self.gpu.surface(
                    windows::Win32::Foundation::HWND(window.hwnd),
                    width,
                    height,
                )?;
                self.decorations.insert(
                    id,
                    Decoration {
                        focus_from: if active { 1.0 } else { 0.0 },
                        focus_to: if active { 1.0 } else { 0.0 },
                        focus_start: Instant::now(),
                        canvas,
                        window,
                        active,
                        dirty: true,
                        position: None,
                        margin,
                    },
                );
                redraw = true;
            }
            let decoration = self.decorations.get_mut(&id).unwrap();
            let focus_duration = if config.animation.enabled && !config.motion.reduced_motion {
                config.motion.focus_ms
            } else {
                0
            };
            let progress = config.motion.ease(
                (decoration.focus_start.elapsed().as_secs_f32() * 1000.0
                    / focus_duration.max(1) as f32)
                    .min(1.0),
            );
            let mut focus =
                decoration.focus_from + (decoration.focus_to - decoration.focus_from) * progress;
            if decoration.active != active {
                decoration.focus_from = focus;
                decoration.focus_to = if active { 1.0 } else { 0.0 };
                decoration.focus_start = Instant::now();
            }
            if focus_duration == 0 {
                focus = if active { 1.0 } else { 0.0 };
            }
            redraw |= decoration.focus_from != decoration.focus_to;
            if decoration.focus_start.elapsed().as_millis() >= focus_duration as u128 {
                decoration.focus_from = decoration.focus_to;
                focus = decoration.focus_to;
            }
            let border_color =
                hyprsill_core::theme::mix(inactive_color, active_color, focus.clamp(0.0, 1.0));
            let resized = decoration.canvas.resize(&self.gpu, width, height)?;
            let region_changed =
                resized || decoration.position.is_none() || decoration.margin != margin;
            redraw |= region_changed || decoration.active != active || decoration.dirty;
            if region_changed {
                // A real window region excludes the application content from hit testing,
                // including across process/thread boundaries (HTTRANSPARENT alone does not).
                unsafe {
                    let outer = CreateRectRgn(0, 0, width, height);
                    let inner = CreateRectRgn(
                        margin,
                        margin,
                        margin + visible.width,
                        margin + visible.height,
                    );
                    if !outer.is_null() && !inner.is_null() {
                        CombineRgn(outer, outer, inner, RGN_DIFF);
                        if SetWindowRgn(decoration.window.hwnd, outer, 0) == 0 {
                            DeleteObject(outer);
                        }
                    } else if !outer.is_null() {
                        DeleteObject(outer);
                    }
                    if !inner.is_null() {
                        DeleteObject(inner);
                    }
                }
                decoration.margin = margin;
            }
            if redraw {
                self.gpu.draw(&decoration.canvas, |context| {
                    unsafe {
                        for layer in 0..shadow {
                            let alpha = 0.12 * (1.0 - layer as f32 / shadow.max(1) as f32).powi(2);
                            let brush = context.CreateSolidColorBrush(
                                &D2D1_COLOR_F {
                                    r: 0.0,
                                    g: 0.0,
                                    b: 0.0,
                                    a: alpha,
                                },
                                None,
                            )?;
                            let inset = (shadow - layer) as f32;
                            context.DrawRectangle(
                                &box_rect(
                                    inset,
                                    inset,
                                    width as f32 - 2.0 * inset,
                                    height as f32 - 2.0 * inset,
                                ),
                                &brush,
                                2.0,
                                None,
                            );
                        }
                        if border > 0 {
                            let brush =
                                context.CreateSolidColorBrush(&color(border_color, 1.0), None)?;
                            let inset = shadow as f32 + border as f32 / 2.0;
                            context.DrawRectangle(
                                &box_rect(
                                    inset,
                                    inset,
                                    width as f32 - 2.0 * inset,
                                    height as f32 - 2.0 * inset,
                                ),
                                &brush,
                                border as f32,
                                None,
                            );
                        }
                    }
                    Ok(())
                })?;
                decoration.active = active;
                decoration.dirty = false;
                changed = true;
            }
            let position = Rect {
                x: visible.x - margin,
                y: visible.y - margin,
                width,
                height,
            };
            let moved = decoration.position != Some(position);
            unsafe {
                if moved || GetWindow(decoration.window.hwnd, GW_HWNDPREV) != handle(id) {
                    let placed = SetWindowPos(
                        decoration.window.hwnd,
                        handle(id),
                        visible.x - margin,
                        visible.y - margin,
                        width,
                        height,
                        SWP_NOACTIVATE
                            | SWP_SHOWWINDOW
                            | if moved { 0 } else { SWP_NOMOVE | SWP_NOSIZE },
                    );
                    if placed == 0 {
                        bail!(
                            "Position decoration for {id:#x}: {}",
                            last_error("SetWindowPos")
                        );
                    }
                    decoration.position = Some(position);
                }
            }
        }
        if changed {
            self.gpu.commit()?;
        }
        self.panels.paint(&self.gpu, config)?;
        self.dirty = false;
        Ok(())
    }
}

pub(crate) fn enable_backdrop(hwnd: HWND, requested: bool) -> bool {
    unsafe {
        let mut transparency = 1u32;
        let mut bytes = size_of::<u32>() as u32;
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize").as_ptr(),
            wide("EnableTransparency").as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            &mut transparency as *mut _ as *mut _,
            &mut bytes,
        );
        let mut contrast = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            &mut contrast as *mut _ as *mut _,
            0,
        );
        let enabled = requested
            && transparency != 0
            && contrast.dwFlags & HCF_HIGHCONTRASTON == 0
            && GetSystemMetrics(SM_REMOTESESSION) == 0;
        // DWMWA_SYSTEMBACKDROP_TYPE / DWMSBT_TRANSIENTWINDOW (Windows 11 22H2+).
        // Older Windows versions reject the attribute and retain the opaque fallback.
        let value: u32 = if enabled { 3 } else { 1 };
        DwmSetWindowAttribute(
            hwnd,
            38,
            &value as *const _ as *const _,
            size_of::<u32>() as u32,
        ) >= 0
            && enabled
    }
}
