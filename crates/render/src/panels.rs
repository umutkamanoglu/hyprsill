use crate::gpu::{Canvas, Gpu, box_rect, icon, rounded, text};
use anyhow::{Result, ensure};
use hyprsill_core::{Config, Desktop, Monitor, Rect, ThemeTokens, WindowId};
use hyprsill_windows::{AppEntry, Pixels, SystemStatus, WM_PANEL, wide};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    ptr::{null, null_mut},
    time::Instant,
};
use windows::Win32::Graphics::Direct2D::{Common::*, *};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const QUERY: u32 = 1;
const UP: u32 = 2;
const DOWN: u32 = 3;
const ACTIVATE: u32 = 4;
const ESCAPE: u32 = 5;
const LOST: u32 = 6;
const CLICK: u32 = 7;
const DRAG: u32 = 8;
const REPAINT: u32 = 9;
const HOVER: u32 = 10;
fn post(hwnd: HWND, kind: u32, data: u32) {
    let target = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as HWND;
    if !target.is_null() {
        unsafe {
            PostMessageW(
                target,
                WM_PANEL,
                hwnd as usize,
                (((kind as u64) << 32) | data as u64) as isize,
            );
        }
    }
}
unsafe extern "system" fn proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_COMMAND if ((w >> 16) & 0xffff) == EN_CHANGE as usize => {
            post(hwnd, QUERY, 0);
            0
        }
        WM_KEYDOWN => {
            let kind = match w as u16 {
                VK_UP => UP,
                VK_DOWN => DOWN,
                VK_RETURN => ACTIVATE,
                VK_ESCAPE => ESCAPE,
                _ => 0,
            };
            if kind != 0 {
                post(hwnd, kind, 0);
                return 0;
            }
            unsafe { DefWindowProcW(hwnd, message, w, l) }
        }
        WM_LBUTTONUP => {
            post(hwnd, CLICK, l as u32);
            0
        }
        WM_MOUSEMOVE => {
            post(hwnd, if w & 1 != 0 { DRAG } else { HOVER }, l as u32);
            0
        }
        WM_MOUSEWHEEL => {
            post(hwnd, if (w >> 16) as i16 > 0 { UP } else { DOWN }, 0);
            0
        }
        WM_ACTIVATE if w as u16 as u32 == WA_INACTIVE => {
            post(hwnd, LOST, 0);
            0
        }
        WM_CLOSE => {
            post(hwnd, ESCAPE, 0);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            unsafe {
                ValidateRect(hwnd, null());
            }
            post(hwnd, REPAINT, 0);
            0
        }
        WM_CTLCOLOREDIT => unsafe {
            let dc = w as HDC;
            let brush = GetPropW(hwnd, wide("Hyprsill.PanelBrush").as_ptr());
            let fg = GetPropW(hwnd, wide("Hyprsill.PanelText").as_ptr()) as usize as u32;
            let bg = GetPropW(hwnd, wide("Hyprsill.PanelBg").as_ptr()) as usize as u32;
            SetBkColor(dc, bg);
            SetTextColor(dc, fg);
            brush as isize
        },
        _ => unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
}
unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if message == WM_KEYDOWN {
        let kind = match w as u16 {
            VK_UP => UP,
            VK_DOWN => DOWN,
            VK_RETURN => ACTIVATE,
            VK_ESCAPE => ESCAPE,
            _ => 0,
        };
        if kind != 0 {
            post(unsafe { GetParent(hwnd) }, kind, 0);
            return 0;
        }
    }
    if message == WM_CHAR && matches!(w as u16, 13 | 27) {
        return 0;
    }
    unsafe { DefSubclassProc(hwnd, message, w, l) }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PanelKind {
    Launcher,
    Controls,
    Overview,
}
#[derive(Clone)]
enum Candidate {
    App(usize),
    Window(WindowId),
}
pub enum PanelAction {
    None,
    Close,
    Launch(AppEntry),
    Focus(WindowId),
    Settings,
    Volume(f32),
    Mute(bool),
    Wallpaper,
    Capture,
}
struct PanelWindow {
    blur: bool,
    canvas: Canvas,
    hwnd: HWND,
    edit: HWND,
    font: HFONT,
    brush: HBRUSH,
    previous: WindowId,
    rect: Rect,
    start: Instant,
    closing: Option<(Instant, bool)>,
    scale: f32,
}
impl Drop for PanelWindow {
    fn drop(&mut self) {
        unsafe {
            RemovePropW(self.hwnd, wide("Hyprsill.PanelBrush").as_ptr());
            DestroyWindow(self.hwnd);
            DeleteObject(self.font);
            DeleteObject(self.brush);
        }
    }
}
pub struct ShellPanels {
    window: Option<PanelWindow>,
    pub kind: PanelKind,
    catalog: Vec<AppEntry>,
    windows: Vec<(WindowId, String, String)>,
    query: String,
    selected: usize,
    candidates: Vec<Candidate>,
    icons: BTreeMap<String, ID2D1Bitmap1>,
    requested: Vec<(String, String)>,
    pub status: SystemStatus,
    dirty: bool,
    theme: ThemeTokens,
    recents: Vec<String>,
    notice: String,
    pub previews: BTreeMap<WindowId, ID2D1Bitmap1>,
    pub capture_notice: String,
}
impl ShellPanels {
    pub fn new(target: HWND, theme: ThemeTokens) -> Result<Self> {
        unsafe {
            let class = wide("Hyprsill.Panel.v1");
            ensure!(
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(proc),
                    hInstance: GetModuleHandleW(null()),
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    lpszClassName: class.as_ptr(),
                    ..Default::default()
                }) != 0,
                "register panel class"
            );
        }
        let _ = target;
        let recents = recent_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .filter(|s| s.len() < 65536)
            .map(|s| s.lines().take(20).map(str::to_owned).collect())
            .unwrap_or_default();
        Ok(Self {
            window: None,
            kind: PanelKind::Launcher,
            catalog: Vec::new(),
            windows: Vec::new(),
            query: String::new(),
            selected: 0,
            candidates: Vec::new(),
            icons: BTreeMap::new(),
            requested: Vec::new(),
            status: SystemStatus::default(),
            dirty: true,
            theme,
            recents,
            notice: String::new(),
            previews: BTreeMap::new(),
            capture_notice: String::new(),
        })
    }
    pub fn visible(&self) -> bool {
        self.window.is_some()
    }
    pub fn previous(&self) -> Option<WindowId> {
        self.window.as_ref().map(|w| w.previous)
    }
    pub fn hwnd(&self) -> HWND {
        self.window.as_ref().map(|w| w.hwnd).unwrap_or(null_mut())
    }
    pub fn set_theme(&mut self, theme: ThemeTokens) {
        if self.theme != theme {
            self.theme = theme;
            self.dirty = true;
            if let Some(w) = &mut self.window {
                unsafe {
                    DeleteObject(w.brush);
                    w.brush = CreateSolidBrush(rgb(self.theme.elevated));
                    SetPropW(w.hwnd, wide("Hyprsill.PanelBrush").as_ptr(), w.brush);
                    SetPropW(
                        w.hwnd,
                        wide("Hyprsill.PanelText").as_ptr(),
                        rgb(self.theme.foreground) as usize as HANDLE,
                    );
                    SetPropW(
                        w.hwnd,
                        wide("Hyprsill.PanelBg").as_ptr(),
                        rgb(self.theme.elevated) as usize as HANDLE,
                    );
                    InvalidateRect(w.edit, null(), 1);
                }
            }
        }
    }
    pub fn set_catalog(&mut self, catalog: Vec<AppEntry>) {
        self.catalog = catalog;
        self.filter();
    }
    pub fn set_status(&mut self, status: SystemStatus) {
        self.status = status;
        self.dirty = true;
    }
    pub fn notice(&mut self, notice: String) {
        self.notice = notice;
        self.dirty = true;
    }
    pub fn capture_dirty(&mut self) {
        self.dirty = true;
    }
    pub fn record(&mut self, id: String) {
        self.recents.retain(|entry| *entry != id);
        self.recents.insert(0, id);
        self.recents.truncate(20);
        if let Some(path) = recent_path() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, self.recents.join("\n"));
        }
    }
    pub fn set_icon(&mut self, gpu: &Gpu, key: String, pixels: &Pixels) -> Result<()> {
        if self.icons.len() > 256 {
            self.icons.pop_first();
        }
        unsafe {
            let bitmap = gpu.context.CreateBitmap(
                D2D_SIZE_U {
                    width: pixels.width,
                    height: pixels.height,
                },
                Some(pixels.data.as_ptr() as *const _),
                pixels.width * 4,
                &D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                },
            )?;
            self.icons.insert(key, bitmap);
        }
        self.dirty = true;
        Ok(())
    }
    pub fn requested_icons(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.requested)
    }
    pub fn open(
        &mut self,
        kind: PanelKind,
        gpu: &Gpu,
        target: HWND,
        monitor: &Monitor,
        desktop: &Desktop,
        config: &Config,
    ) -> Result<()> {
        let previous = self
            .window
            .as_ref()
            .map(|w| w.previous)
            .unwrap_or_else(hyprsill_windows::foreground);
        self.window.take();
        self.previews.clear();
        self.kind = kind;
        self.query.clear();
        self.notice.clear();
        self.selected = 0;
        self.windows = desktop
            .windows
            .values()
            .filter(|w| !w.minimized)
            .map(|w| (w.id, w.title.clone(), w.process.clone()))
            .collect();
        let scale = monitor.dpi as f32 / 96.0;
        let s = |n: f32| (n * scale).round() as i32;
        let width = s(if kind == PanelKind::Controls {
            420.0
        } else {
            680.0
        })
        .min(monitor.work.width - 24)
        .max(250);
        let height = s(if kind == PanelKind::Controls {
            490.0
        } else {
            620.0
        })
        .min(monitor.work.height - 24)
        .max(250);
        let rect = Rect {
            x: if kind == PanelKind::Controls {
                monitor.work.x + monitor.work.width - width - s(12.0)
            } else {
                monitor.work.x + (monitor.work.width - width) / 2
            },
            y: monitor.work.y + s(18.0),
            width,
            height,
        };
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP,
                wide("Hyprsill.Panel.v1").as_ptr(),
                wide("Hyprsill").as_ptr(),
                WS_POPUP | WS_CLIPCHILDREN,
                rect.x,
                rect.y,
                width,
                height,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            ensure!(!hwnd.is_null(), "create desktop panel");
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, target as isize);
            let brush = CreateSolidBrush(rgb(self.theme.elevated));
            let font = CreateFontW(
                -s(18.0),
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                CLEARTYPE_QUALITY as u32,
                0,
                wide(&config.bar.font).as_ptr(),
            );
            let canvas = match gpu.surface_layer(
                windows::Win32::Foundation::HWND(hwnd),
                width,
                height,
                false,
            ) {
                Ok(canvas) => canvas,
                Err(error) => {
                    DestroyWindow(hwnd);
                    DeleteObject(font);
                    DeleteObject(brush);
                    return Err(error);
                }
            };
            let mut window = PanelWindow {
                blur: crate::surfaces::enable_backdrop(hwnd, config.appearance.blur),
                canvas,
                hwnd,
                edit: null_mut(),
                font,
                brush,
                previous,
                rect,
                start: Instant::now(),
                closing: None,
                scale,
            };
            SetPropW(hwnd, wide("Hyprsill.PanelBrush").as_ptr(), brush);
            SetPropW(
                hwnd,
                wide("Hyprsill.PanelText").as_ptr(),
                rgb(self.theme.foreground) as usize as HANDLE,
            );
            SetPropW(
                hwnd,
                wide("Hyprsill.PanelBg").as_ptr(),
                rgb(self.theme.elevated) as usize as HANDLE,
            );
            let radius = s(self.theme.radius * 2.0);
            let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, radius, radius);
            if SetWindowRgn(hwnd, region, 0) == 0 {
                DeleteObject(region);
            }
            if kind == PanelKind::Launcher {
                let edit = CreateWindowExW(
                    0,
                    wide("EDIT").as_ptr(),
                    wide("").as_ptr(),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
                    s(58.0),
                    s(64.0),
                    width - s(84.0),
                    s(34.0),
                    hwnd,
                    1 as HMENU,
                    GetModuleHandleW(null()),
                    null(),
                );
                ensure!(!edit.is_null(), "create search input");
                window.edit = edit;
                SendMessageW(edit, WM_SETFONT, font as usize, 1);
                SendMessageW(edit, EM_SETLIMITTEXT, 512, 0);
                SendMessageW(
                    edit,
                    EM_SETCUEBANNER,
                    1,
                    wide("Uygulama veya pencere ara").as_ptr() as isize,
                );
                SetWindowSubclass(edit, Some(edit_proc), 1, 0);
            }
            self.window = Some(window);
            self.filter();
            self.dirty = true;
            self.paint(gpu, config)?;
            self.advance(config);
            if config.animation.enabled && !config.motion.reduced_motion {
                self.window.as_ref().unwrap().canvas.animate_opacity(
                    gpu,
                    0.0,
                    1.0,
                    config.motion.panel_ms,
                    &config.motion,
                )?;
                gpu.commit()?;
            }
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            if !self.window.as_ref().unwrap().edit.is_null() {
                SetFocus(self.window.as_ref().unwrap().edit);
            }
        }
        Ok(())
    }
    pub fn close(&mut self, gpu: &Gpu, config: &Config, restore: bool) -> Result<()> {
        if let Some(window) = &mut self.window {
            if window.closing.is_none() {
                window.closing = Some((Instant::now(), restore));
                if !config.motion.reduced_motion && config.animation.enabled {
                    window.canvas.animate_opacity(
                        gpu,
                        1.0,
                        0.0,
                        config.motion.panel_ms,
                        &config.motion,
                    )?;
                    gpu.commit()?;
                }
                unsafe {
                    if !window.edit.is_null() {
                        ShowWindow(window.edit, SW_HIDE);
                    }
                }
            }
        }
        Ok(())
    }
    pub fn animating(&self, config: &Config) -> bool {
        self.window.as_ref().is_some_and(|w| {
            w.closing.is_some()
                || w.start.elapsed().as_millis()
                    < (if config.motion.reduced_motion || !config.animation.enabled {
                        0
                    } else {
                        config.motion.panel_ms
                    }) as u128
        })
    }
    pub fn advance(&mut self, config: &Config) -> Option<(WindowId, bool)> {
        let window = self.window.as_ref()?;
        let duration = if config.motion.reduced_motion || !config.animation.enabled {
            1
        } else {
            config.motion.panel_ms.max(1)
        };
        let elapsed = window
            .closing
            .as_ref()
            .map(|c| c.0.elapsed())
            .unwrap_or_else(|| window.start.elapsed());
        let t = if config.motion.reduced_motion || !config.animation.enabled {
            1.0
        } else {
            (elapsed.as_secs_f32() * 1000.0 / duration as f32).min(1.0)
        };
        let offset = if window.closing.is_some() {
            config.motion.ease(t) * -10.0
        } else {
            (1.0 - config.motion.ease(t)) * -10.0
        };
        unsafe {
            SetWindowPos(
                window.hwnd,
                null_mut(),
                window.rect.x,
                window.rect.y + (offset * window.scale).round() as i32,
                0,
                0,
                SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        if t >= 1.0 {
            if let Some((_, restore)) = window.closing {
                let previous = window.previous;
                self.window.take();
                self.previews.clear();
                return Some((previous, restore));
            }
        }
        None
    }
    fn filter(&mut self) {
        let query = self.query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        let mut matches: Vec<(i32, Candidate)> = Vec::new();
        for (i, entry) in self.catalog.iter().enumerate() {
            let name = entry.name.to_lowercase();
            if terms.iter().all(|t| name.contains(t)) {
                let rank = if !query.is_empty() && name.starts_with(&query) {
                    0
                } else {
                    40
                };
                let recent = self
                    .recents
                    .iter()
                    .position(|id| *id == entry.id)
                    .map(|n| n as i32)
                    .unwrap_or(30);
                matches.push((rank + recent, Candidate::App(i)));
            }
        }
        for (id, title, process) in &self.windows {
            let name = format!("{title} {process}").to_lowercase();
            if terms.iter().all(|t| name.contains(t)) {
                matches.push((
                    if query.is_empty() { 80 } else { 20 },
                    Candidate::Window(*id),
                ));
            }
        }
        matches.sort_by_key(|m| m.0);
        self.candidates = matches.into_iter().map(|(_, c)| c).collect();
        self.selected = self.selected.min(self.candidates.len().saturating_sub(1));
        self.dirty = true;
    }
    fn chosen(&self) -> PanelAction {
        match self.candidates.get(self.selected) {
            Some(Candidate::App(index)) => PanelAction::Launch(self.catalog[*index].clone()),
            Some(Candidate::Window(id)) => PanelAction::Focus(*id),
            None => PanelAction::None,
        }
    }
    pub fn event(&mut self, hwnd: HWND, encoded: u64) -> PanelAction {
        let Some(window) = &self.window else {
            return PanelAction::None;
        };
        if hwnd != window.hwnd || window.closing.is_some() {
            return PanelAction::None;
        }
        let kind = (encoded >> 32) as u32;
        let data = encoded as u32;
        let x = (data as u16 as i16) as f32 / window.scale;
        let y = ((data >> 16) as u16 as i16) as f32 / window.scale;
        match kind {
            QUERY => {
                let count = unsafe { GetWindowTextLengthW(window.edit) }.max(0) as usize;
                let mut text = vec![0u16; count + 1];
                unsafe {
                    GetWindowTextW(window.edit, text.as_mut_ptr(), text.len() as i32);
                }
                let text = String::from_utf16_lossy(&text[..count]);
                if self.query != text {
                    self.query = text;
                    self.selected = 0;
                    self.filter();
                }
            }
            ESCAPE => return PanelAction::Close,
            LOST => {
                self.notice = "focus-lost".into();
                return PanelAction::Close;
            }
            REPAINT => self.dirty = true,
            UP | DOWN => {
                if self.kind == PanelKind::Overview {
                    let max = self.windows.len().min(6).saturating_sub(1);
                    self.selected = if kind == UP {
                        self.selected.saturating_sub(1)
                    } else {
                        (self.selected + 1).min(max)
                    };
                    self.dirty = true;
                    return PanelAction::None;
                }
                if self.kind != PanelKind::Launcher {
                    return PanelAction::None;
                }
                let max = self.candidates.len().saturating_sub(1);
                self.selected = if kind == UP {
                    self.selected.saturating_sub(1)
                } else {
                    (self.selected + 1).min(max)
                };
                self.dirty = true;
            }
            ACTIVATE => {
                return match self.kind {
                    PanelKind::Launcher => self.chosen(),
                    PanelKind::Overview => self
                        .windows
                        .get(self.selected)
                        .map(|w| PanelAction::Focus(w.0))
                        .unwrap_or(PanelAction::None),
                    PanelKind::Controls => PanelAction::None,
                };
            }
            CLICK | DRAG | HOVER => {
                if self.kind == PanelKind::Launcher {
                    let row = ((y - 122.0) / 56.0).floor() as i32;
                    let first = self.selected.saturating_sub(7);
                    if y >= 122.0
                        && row >= 0
                        && row < 8
                        && first + (row as usize) < self.candidates.len()
                    {
                        self.selected = first + row as usize;
                        self.dirty = true;
                        if kind == CLICK {
                            return self.chosen();
                        }
                    }
                } else if self.kind == PanelKind::Controls {
                    if (118.0..=175.0).contains(&y) && self.status.volume.is_some() && kind != HOVER
                    {
                        let value = ((x - 28.0)
                            / (window.rect.width as f32 / window.scale - 56.0).max(1.0))
                        .clamp(0.0, 1.0);
                        self.status.volume = Some(value);
                        self.dirty = true;
                        return PanelAction::Volume(value);
                    }
                    if kind == CLICK {
                        if (70.0..110.0).contains(&y) {
                            return PanelAction::Mute(!self.status.muted);
                        }
                        if (220.0..285.0).contains(&y) {
                            return PanelAction::Wallpaper;
                        }
                        if y > 350.0 && y < 410.0 {
                            return PanelAction::Settings;
                        }
                    }
                } else if self.kind == PanelKind::Overview && kind == CLICK {
                    if y < 94.0 || y > 514.0 {
                        return PanelAction::None;
                    }
                    let column = if x > window.rect.width as f32 / window.scale / 2.0 {
                        1
                    } else {
                        0
                    };
                    let row = ((y - 94.0) / 140.0).floor() as usize;
                    let index = row * 2 + column;
                    if let Some((id, _, _)) = self.windows.get(index) {
                        return PanelAction::Focus(*id);
                    }
                }
            }
            _ => {}
        }
        PanelAction::None
    }
    pub fn lost_focus(&self) -> bool {
        self.notice == "focus-lost"
    }
    pub fn paint(&mut self, gpu: &Gpu, config: &Config) -> Result<()> {
        let Some(window) = &self.window else {
            return Ok(());
        };
        if !self.dirty {
            return Ok(());
        }
        let theme = self.theme.clone();
        let scale = window.scale;
        let width = window.rect.width as f32 / scale;
        let height = window.rect.height as f32 / scale;
        let normal = gpu.text_format(&config.bar.font, 13.0 * scale)?;
        let heading = gpu.text_format(&config.bar.font, 21.0 * scale)?;
        let small = gpu.text_format(&config.bar.font, 11.0 * scale)?;
        let first = self.selected.saturating_sub(7);
        let mut requested = Vec::new();
        gpu.draw(&window.canvas, |context| {
            let r = |x: f32, y: f32, w: f32, h: f32| {
                box_rect(x * scale, y * scale, w * scale, h * scale)
            };
            rounded(
                context,
                r(0.0, 0.0, width, height),
                theme.radius * scale,
                theme.background,
                if window.blur { theme.opacity } else { 1.0 },
            )?;
            let title = match self.kind {
                PanelKind::Launcher => "Uygulamalar",
                PanelKind::Controls => "Hızlı kontroller",
                PanelKind::Overview => "Pencere sahnesi",
            };
            text(
                context,
                &heading,
                title,
                r(26.0, 14.0, width - 52.0, 36.0),
                theme.foreground,
            )?;
            if self.kind == PanelKind::Launcher {
                rounded(
                    context,
                    r(18.0, 58.0, width - 36.0, 48.0),
                    10.0 * scale,
                    theme.elevated,
                    1.0,
                )?;
                icon(
                    context,
                    "search",
                    28.0 * scale,
                    71.0 * scale,
                    20.0 * scale,
                    theme.secondary,
                )?;
                if self.candidates.is_empty() {
                    text(
                        context,
                        &normal,
                        if self.catalog.is_empty() {
                            "Uygulamalar hazırlanıyor…"
                        } else {
                            "Eşleşen uygulama veya pencere yok"
                        },
                        r(28.0, 140.0, width - 56.0, 36.0),
                        theme.secondary,
                    )?;
                }
                for (row, candidate) in self.candidates.iter().skip(first).take(8).enumerate() {
                    let index = first + row;
                    let y = 122.0 + row as f32 * 56.0;
                    if y + 48.0 > height - 45.0 {
                        break;
                    }
                    if index == self.selected {
                        rounded(
                            context,
                            r(18.0, y, width - 36.0, 50.0),
                            10.0 * scale,
                            theme.elevated,
                            1.0,
                        )?;
                    }
                    let (name, detail, key, path) = match candidate {
                        Candidate::App(i) => {
                            let e = &self.catalog[*i];
                            (
                                e.name.as_str(),
                                e.detail.as_str(),
                                e.id.as_str(),
                                Some(e.path.as_str()),
                            )
                        }
                        Candidate::Window(id) => {
                            let e = self.windows.iter().find(|w| w.0 == *id).unwrap();
                            (e.1.as_str(), "Açık pencereye geç", "", None)
                        }
                    };
                    rounded(
                        context,
                        r(27.0, y + 9.0, 32.0, 32.0),
                        8.0 * scale,
                        theme.surface,
                        1.0,
                    )?;
                    if let Some(image) = self.icons.get(key) {
                        unsafe {
                            context.DrawBitmap(
                                image,
                                Some(&r(29.0, y + 11.0, 28.0, 28.0)),
                                1.0,
                                D2D1_INTERPOLATION_MODE_LINEAR,
                                None,
                                None,
                            );
                        }
                    } else {
                        icon(
                            context,
                            "app",
                            33.0 * scale,
                            (y + 15.0) * scale,
                            20.0 * scale,
                            theme.accent,
                        )?;
                        if let Some(path) = path {
                            requested.push((key.to_owned(), path.to_owned()));
                        }
                    }
                    text(
                        context,
                        &normal,
                        name,
                        r(74.0, y + 3.0, width - 105.0, 25.0),
                        theme.foreground,
                    )?;
                    text(
                        context,
                        &small,
                        detail,
                        r(74.0, y + 26.0, width - 105.0, 18.0),
                        theme.secondary,
                    )?;
                }
                text(
                    context,
                    &small,
                    &format!(
                        "{} sonuç     Enter açar, Esc kapatır",
                        self.candidates.len()
                    ),
                    r(28.0, height - 35.0, width - 56.0, 22.0),
                    theme.secondary,
                )?;
            } else if self.kind == PanelKind::Controls {
                rounded(
                    context,
                    r(18.0, 64.0, width - 36.0, 130.0),
                    12.0 * scale,
                    theme.surface,
                    1.0,
                )?;
                icon(
                    context,
                    "volume",
                    28.0 * scale,
                    80.0 * scale,
                    22.0 * scale,
                    theme.accent,
                )?;
                let label = match self.status.volume {
                    Some(v) => format!(
                        "Ses  {}%{}",
                        (v * 100.0).round() as u32,
                        if self.status.muted { " — sessiz" } else { "" }
                    ),
                    None => "Ses aygıtı bulunamadı".into(),
                };
                text(
                    context,
                    &normal,
                    &label,
                    r(62.0, 73.0, width - 90.0, 32.0),
                    theme.foreground,
                )?;
                rounded(
                    context,
                    r(28.0, 139.0, width - 56.0, 6.0),
                    3.0 * scale,
                    theme.outline,
                    1.0,
                )?;
                rounded(
                    context,
                    r(
                        28.0,
                        139.0,
                        (width - 56.0) * self.status.volume.unwrap_or(0.0),
                        6.0,
                    ),
                    3.0 * scale,
                    theme.accent,
                    1.0,
                )?;
                text(
                    context,
                    &small,
                    "Susturmak için ses başlığına tıklayın",
                    r(28.0, 158.0, width - 56.0, 24.0),
                    theme.secondary,
                )?;
                icon(
                    context,
                    "network",
                    28.0 * scale,
                    205.0 * scale,
                    20.0 * scale,
                    theme.secondary,
                )?;
                text(
                    context,
                    &normal,
                    if self.status.connected {
                        "İnternet bağlantısı var"
                    } else {
                        "İnternet bağlantısı yok"
                    },
                    r(62.0, 199.0, width - 90.0, 32.0),
                    theme.secondary,
                )?;
                rounded(
                    context,
                    r(18.0, 238.0, width - 36.0, 58.0),
                    10.0 * scale,
                    theme.surface,
                    1.0,
                )?;
                icon(
                    context,
                    if config.wallpaper.paused {
                        "play"
                    } else {
                        "pause"
                    },
                    28.0 * scale,
                    256.0 * scale,
                    20.0 * scale,
                    theme.accent,
                )?;
                text(
                    context,
                    &normal,
                    if config.wallpaper.paused {
                        "Wallpaper'ı devam ettir"
                    } else {
                        "Wallpaper videosunu duraklat"
                    },
                    r(62.0, 250.0, width - 85.0, 32.0),
                    theme.foreground,
                )?;
                let power = self
                    .status
                    .battery
                    .map(|b| {
                        format!(
                            "Pil  {b}%{}",
                            if self.status.on_battery {
                                ""
                            } else {
                                " — şarjda"
                            }
                        )
                    })
                    .unwrap_or_else(|| "Güç bağlantısı".into());
                text(
                    context,
                    &normal,
                    &power,
                    r(28.0, 309.0, width - 56.0, 28.0),
                    theme.secondary,
                )?;
                rounded(
                    context,
                    r(18.0, 354.0, width - 36.0, 50.0),
                    10.0 * scale,
                    theme.elevated,
                    1.0,
                )?;
                icon(
                    context,
                    "settings",
                    28.0 * scale,
                    369.0 * scale,
                    20.0 * scale,
                    theme.accent,
                )?;
                text(
                    context,
                    &normal,
                    "Tüm ayarlar",
                    r(62.0, 362.0, width - 90.0, 34.0),
                    theme.foreground,
                )?;
                if !self.notice.is_empty() && self.notice != "focus-lost" {
                    text(
                        context,
                        &small,
                        &self.notice,
                        r(28.0, 420.0, width - 56.0, 40.0),
                        theme.secondary,
                    )?;
                }
            } else {
                text(
                    context,
                    &small,
                    &self.capture_notice,
                    r(26.0, 55.0, width - 52.0, 30.0),
                    theme.secondary,
                )?;
                for (index, (id, title, _)) in self.windows.iter().take(6).enumerate() {
                    let x = 20.0 + (index % 2) as f32 * (width / 2.0);
                    let y = 94.0 + (index / 2) as f32 * 140.0;
                    let w = width / 2.0 - 40.0;
                    rounded(context, r(x, y, w, 108.0), 10.0 * scale, theme.surface, 1.0)?;
                    if let Some(bitmap) = self.previews.get(id) {
                        unsafe {
                            let size = bitmap.GetPixelSize();
                            let factor = (w * scale / size.width as f32)
                                .min(100.0 * scale / size.height as f32);
                            let dw = size.width as f32 * factor;
                            let dh = size.height as f32 * factor;
                            let dest = box_rect(
                                x * scale + (w * scale - dw) / 2.0,
                                y * scale + (108.0 * scale - dh) / 2.0,
                                dw,
                                dh,
                            );
                            context.DrawBitmap(
                                bitmap,
                                Some(&dest),
                                1.0,
                                D2D1_INTERPOLATION_MODE_LINEAR,
                                None,
                                None,
                            );
                        }
                    } else {
                        icon(
                            context,
                            "app",
                            (x + w / 2.0 - 12.0) * scale,
                            (y + 40.0) * scale,
                            24.0 * scale,
                            theme.secondary,
                        )?;
                    }
                    text(
                        context,
                        &small,
                        title,
                        r(x, y + 109.0, w, 23.0),
                        theme.foreground,
                    )?;
                }
                text(
                    context,
                    &small,
                    "Pencereye geçmek için seçin. Esc kapatır.",
                    r(26.0, height - 35.0, width - 52.0, 24.0),
                    theme.secondary,
                )?;
            }
            Ok(())
        })?;
        self.requested.extend(requested);
        self.dirty = false;
        gpu.commit()?;
        Ok(())
    }
}
fn rgb(c: [f32; 3]) -> u32 {
    (c[0] * 255.0) as u32 | (((c[1] * 255.0) as u32) << 8) | (((c[2] * 255.0) as u32) << 16)
}
fn recent_path() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("hyprsill")
            .join("recent-apps.txt"),
    )
}
