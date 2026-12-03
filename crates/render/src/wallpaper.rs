use crate::gpu::{Canvas, Gpu, box_rect, color};
use anyhow::{Context, Result, ensure};
use hyprsill_core::{
    Desktop, Monitor, Rect, Wallpaper, WallpaperFit, WallpaperMode, WallpaperSource, parse_color,
};
use hyprsill_windows::{WM_OPEN_SETTINGS, WM_WALLPAPER, wide};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};
use windows::{
    Win32::{
        Graphics::{
            Direct2D::{Common::*, *},
            Imaging::*,
        },
        Media::MediaFoundation::*,
        System::Com::*,
    },
    core::{BSTR, HRESULT, Interface, PCWSTR, implement},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{LibraryLoader::*, Power::*, Threading::SetEvent},
    UI::WindowsAndMessaging::*,
};

static GENERATION: AtomicUsize = AtomicUsize::new(1);

unsafe extern "system" fn wallpaper_proc(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    let target = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as HWND;
    match message {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_RBUTTONUP => {
            if !target.is_null() {
                unsafe {
                    PostMessageW(target, WM_OPEN_SETTINGS, 0, 0);
                }
            }
            0
        }
        WM_PAINT => {
            unsafe {
                ValidateRect(hwnd, null());
            }
            0
        }
        WM_ERASEBKGND => 1,
        _ => unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
}

struct Window(HWND);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

#[implement(IMFMediaEngineNotify)]
struct MediaNotify {
    target: usize,
    generation: usize,
}
impl IMFMediaEngineNotify_Impl for MediaNotify_Impl {
    fn EventNotify(&self, event: u32, param1: usize, _: u32) -> windows::core::Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_NOTIFYSTABLESTATE.0 as u32 {
            unsafe {
                SetEvent(param1 as HANDLE);
            }
        } else if matches!(event, n if n == MF_MEDIA_ENGINE_EVENT_CANPLAY.0 as u32 || n == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 || n == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 as u32)
        {
            unsafe {
                PostMessageW(
                    self.target as HWND,
                    WM_WALLPAPER,
                    self.generation,
                    event as isize,
                );
            }
        }
        Ok(())
    }
}

struct MediaRuntime {
    module: HMODULE,
    started: bool,
}
impl MediaRuntime {
    fn new() -> Result<Self> {
        unsafe {
            // Windows N/KN can lack Media Foundation. Keep video optional rather
            // than making mfplat.dll a mandatory executable import.
            let module = LoadLibraryExW(
                wide("mfplat.dll").as_ptr(),
                null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            ensure!(
                !module.is_null(),
                "Media Foundation bulunamadı. Windows Media Feature Pack gerekebilir."
            );
            let mut runtime = Self {
                module,
                started: false,
            };
            let proc = GetProcAddress(module, c"MFStartup".as_ptr() as *const u8)
                .context("MFStartup unavailable")?;
            let startup: unsafe extern "system" fn(u32, u32) -> HRESULT = std::mem::transmute(proc);
            startup(MF_VERSION, MFSTARTUP_FULL).ok()?;
            runtime.started = true;
            Ok(runtime)
        }
    }
    fn attributes(&self) -> Result<IMFAttributes> {
        unsafe {
            let proc = GetProcAddress(self.module, c"MFCreateAttributes".as_ptr() as *const u8)
                .context("MFCreateAttributes unavailable")?;
            let call: unsafe extern "system" fn(*mut *mut std::ffi::c_void, u32) -> HRESULT =
                std::mem::transmute(proc);
            let mut raw = null_mut();
            call(&mut raw, 3).ok()?;
            Ok(IMFAttributes::from_raw(raw))
        }
    }
}
impl Drop for MediaRuntime {
    fn drop(&mut self) {
        unsafe {
            if self.started {
                if let Some(proc) = GetProcAddress(self.module, c"MFShutdown".as_ptr() as *const u8)
                {
                    let shutdown: unsafe extern "system" fn() -> HRESULT =
                        std::mem::transmute(proc);
                    let _ = shutdown();
                }
            }
            FreeLibrary(self.module);
        }
    }
}

struct Video {
    engine: IMFMediaEngine,
    _notify: IMFMediaEngineNotify,
    _runtime: MediaRuntime,
    _child: Window,
    generation: usize,
    ready: bool,
    paused: bool,
}
impl Video {
    fn new(parent: HWND, target: HWND, path: &Path, config: &Wallpaper, r: Rect) -> Result<Self> {
        let runtime = MediaRuntime::new()?;
        unsafe {
            let child = Window(CreateWindowExW(
                WS_EX_NOACTIVATE,
                wide("Hyprsill.Wallpaper.v1").as_ptr(),
                wide("Hyprsill Video").as_ptr(),
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                r.width,
                r.height,
                parent,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            ));
            ensure!(!child.0.is_null(), "create wallpaper video window");
            SetWindowLongPtrW(child.0, GWLP_USERDATA, target as isize);
            let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
            let notify: IMFMediaEngineNotify = MediaNotify {
                target: target as usize,
                generation,
            }
            .into();
            let attributes = runtime.attributes()?;
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            attributes.SetUINT64(&MF_MEDIA_ENGINE_PLAYBACK_HWND, child.0 as usize as u64)?;
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let engine = factory.CreateInstance(0, &attributes)?;
            let video = Self {
                engine,
                _notify: notify,
                _runtime: runtime,
                _child: child,
                generation,
                ready: false,
                paused: true,
            };
            video.engine.SetAutoPlay(false)?;
            video.engine.SetLoop(true)?;
            video.engine.SetMuted(config.muted)?;
            video.engine.SetVolume(config.volume as f64 / 100.0)?;
            video
                .engine
                .SetSource(&BSTR::from(path.to_string_lossy().as_ref()))?;
            video.engine.Load()?;
            Ok(video)
        }
    }
    fn fit(&self, source: &WallpaperSource, r: Rect) -> Result<()> {
        unsafe {
            let (mut w, mut h) = (0, 0);
            self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h))?;
            if w == 0 || h == 0 {
                return Ok(());
            }
            let (destination, crop) = placement(
                w as f32,
                h as f32,
                r.width as f32,
                r.height as f32,
                source.fit,
            );
            let crop = MFVideoNormalizedRect {
                left: crop.left / w as f32,
                top: crop.top / h as f32,
                right: crop.right / w as f32,
                bottom: crop.bottom / h as f32,
            };
            let destination = windows::Win32::Foundation::RECT {
                left: destination.left.round() as i32,
                top: destination.top.round() as i32,
                right: destination.right.round() as i32,
                bottom: destination.bottom.round() as i32,
            };
            let rgb = parse_color(&source.color)?;
            let border = MFARGB {
                rgbAlpha: 255,
                rgbRed: (rgb[0] * 255.0) as u8,
                rgbGreen: (rgb[1] * 255.0) as u8,
                rgbBlue: (rgb[2] * 255.0) as u8,
            };
            self.engine.cast::<IMFMediaEngineEx>()?.UpdateVideoStream(
                Some(&crop),
                Some(&destination),
                Some(&border),
            )?;
        }
        Ok(())
    }
    fn pause(&mut self, paused: bool) -> Result<()> {
        if !self.ready || self.paused == paused {
            return Ok(());
        }
        unsafe {
            if paused {
                self.engine.Pause()?;
            } else {
                self.engine.Play()?;
            }
        }
        self.paused = paused;
        Ok(())
    }
}
impl Drop for Video {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}

struct Background {
    video: Option<Video>,
    canvas: Canvas,
    image: Option<ID2D1Bitmap1>,
    window: Window,
    source: WallpaperSource,
    position: Rect,
    slide: usize,
    switched: Instant,
}
pub struct Wallpapers {
    backgrounds: BTreeMap<String, Background>,
    gpu: Option<Gpu>,
    target: HWND,
    directory: PathBuf,
    errors: Vec<String>,
    signature: Option<(Wallpaper, Vec<(String, Rect)>)>,
}

impl Wallpapers {
    pub fn new(target: HWND, directory: PathBuf) -> Result<Self> {
        unsafe {
            let class = wide("Hyprsill.Wallpaper.v1");
            let instance = GetModuleHandleW(null());
            let mut existing = WNDCLASSW::default();
            if GetClassInfoW(instance, class.as_ptr(), &mut existing) == 0 {
                ensure!(
                    RegisterClassW(&WNDCLASSW {
                        lpfnWndProc: Some(wallpaper_proc),
                        hInstance: instance,
                        lpszClassName: class.as_ptr(),
                        ..Default::default()
                    }) != 0,
                    "register wallpaper window"
                );
            }
        }
        Ok(Self {
            backgrounds: BTreeMap::new(),
            gpu: None,
            target,
            directory,
            errors: Vec::new(),
            signature: None,
        })
    }
    pub fn enabled(&self) -> bool {
        !self.backgrounds.is_empty()
    }
    pub fn palette_path(&self, monitor: &str) -> Option<String> {
        let background = self.backgrounds.get(monitor)?;
        let path = if background.source.mode == WallpaperMode::Slideshow {
            background.source.images.get(background.slide)?
        } else {
            &background.source.path
        };
        (!path.is_empty()).then(|| {
            resolve(&self.directory, path)
                .to_string_lossy()
                .into_owned()
        })
    }
    pub fn needs_timer(&self) -> bool {
        self.backgrounds.values().any(|b| {
            b.video.is_some()
                || (b.source.mode == WallpaperMode::Slideshow && b.source.images.len() > 1)
        })
    }
    pub fn invalidate(&mut self) {
        if self.backgrounds.values().any(|b| {
            (b.source.mode == WallpaperMode::Video && b.video.is_none())
                || (matches!(
                    b.source.mode,
                    WallpaperMode::Image | WallpaperMode::Slideshow
                ) && b.image.is_none())
        }) {
            self.signature = None;
        }
    }
    pub fn take_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.errors)
    }

    pub fn sync(&mut self, monitors: &[Monitor], config: &Wallpaper) -> Result<()> {
        let signature = (
            config.clone(),
            monitors
                .iter()
                .map(|m| (m.name.clone(), m.bounds))
                .collect(),
        );
        if self.signature.as_ref() == Some(&signature) {
            return Ok(());
        }
        if let Some((previous, bounds)) = &self.signature {
            if config.enabled
                && previous.enabled
                && *bounds == signature.1
                && monitors
                    .iter()
                    .all(|m| previous.source(&m.name) == config.source(&m.name))
            {
                for background in self.backgrounds.values_mut() {
                    if let Some(video) = &background.video {
                        unsafe {
                            video.engine.SetMuted(config.muted)?;
                            video.engine.SetVolume(config.volume as f64 / 100.0)?;
                        }
                    }
                }
                self.signature = Some(signature);
                return Ok(());
            }
        }
        if !config.enabled {
            self.backgrounds.clear();
            self.gpu.take();
            self.signature = Some(signature);
            return Ok(());
        }
        if self.gpu.is_none() {
            self.gpu = Some(Gpu::new()?);
        }
        let mut next = BTreeMap::new();
        for monitor in monitors {
            let result = self.create(monitor, config);
            match result {
                Ok(background) => {
                    next.insert(monitor.name.clone(), background);
                }
                Err(error) => self.errors.push(format!("{}: {error:#}", monitor.name)),
            }
        }
        if let Some(gpu) = &self.gpu {
            gpu.commit()?;
        }
        self.backgrounds = next;
        self.signature = Some(signature);
        Ok(())
    }

    fn create(&mut self, monitor: &Monitor, config: &Wallpaper) -> Result<Background> {
        let gpu = self.gpu.as_ref().unwrap();
        let source = config.source(&monitor.name);
        unsafe {
            let window = Window(CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                wide("Hyprsill.Wallpaper.v1").as_ptr(),
                wide("Hyprsill Wallpaper").as_ptr(),
                WS_POPUP | WS_CLIPCHILDREN,
                monitor.bounds.x,
                monitor.bounds.y,
                monitor.bounds.width,
                monitor.bounds.height,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            ));
            ensure!(!window.0.is_null(), "create wallpaper surface");
            SetWindowLongPtrW(window.0, GWLP_USERDATA, self.target as isize);
            let canvas = gpu.surface_layer(
                windows::Win32::Foundation::HWND(window.0),
                monitor.bounds.width,
                monitor.bounds.height,
                false,
            )?;
            let mut background = Background {
                video: None,
                canvas,
                image: None,
                window,
                source,
                position: monitor.bounds,
                slide: 0,
                switched: Instant::now(),
            };
            match background.source.mode {
                WallpaperMode::Image | WallpaperMode::Slideshow => {
                    let image = if background.source.mode == WallpaperMode::Slideshow {
                        background
                            .source
                            .images
                            .first()
                            .cloned()
                            .unwrap_or_default()
                    } else {
                        background.source.path.clone()
                    };
                    match load_image(
                        gpu,
                        &resolve(&self.directory, &image),
                        monitor.bounds,
                        background.source.fit,
                    ) {
                        Ok(bitmap) => background.image = Some(bitmap),
                        Err(error) => self
                            .errors
                            .push(format!("{}: resim açılamadı: {error:#}", monitor.name)),
                    }
                }
                WallpaperMode::Video => {
                    let path = resolve(&self.directory, &background.source.path);
                    match std::fs::metadata(&path)
                        .context("video file not found")
                        .and_then(|m| {
                            ensure!(m.is_file(), "video path must be a file");
                            Video::new(
                                background.window.0,
                                self.target,
                                &path,
                                config,
                                monitor.bounds,
                            )
                        }) {
                        Ok(video) => background.video = Some(video),
                        Err(error) => self
                            .errors
                            .push(format!("{}: video açılamadı: {error:#}", monitor.name)),
                    }
                }
                WallpaperMode::Color => {}
            }
            paint(gpu, &background)?;
            place_background(background.window.0, monitor.bounds);
            Ok(background)
        }
    }

    pub fn tick(&mut self, desktop: &Desktop, config: &Wallpaper) -> Result<()> {
        let mut power = SYSTEM_POWER_STATUS::default();
        let battery = unsafe { GetSystemPowerStatus(&mut power) != 0 && power.ACLineStatus == 0 };
        let Some(gpu) = &self.gpu else {
            return Ok(());
        };
        let mut changed = false;
        for (monitor, background) in &mut self.backgrounds {
            let fullscreen = desktop.windows.values().any(|w| {
                w.monitor == *monitor && w.fullscreen && !w.minimized && desktop.visible(w)
            });
            if let Some(video) = &mut background.video {
                if let Err(error) = video.pause(
                    config.paused
                        || (config.pause_on_fullscreen && fullscreen)
                        || (config.pause_on_battery && battery),
                ) {
                    self.errors.push(format!(
                        "{monitor}: video durumu değiştirilemedi: {error:#}"
                    ));
                }
            }
            if background.source.mode == WallpaperMode::Slideshow
                && background.switched.elapsed().as_secs() >= config.interval_seconds as u64
                && !background.source.images.is_empty()
            {
                background.slide = (background.slide + 1) % background.source.images.len();
                background.switched = Instant::now();
                let path = resolve(&self.directory, &background.source.images[background.slide]);
                match load_image(gpu, &path, background.position, background.source.fit) {
                    Ok(bitmap) => {
                        background.image = Some(bitmap);
                        paint(gpu, background)?;
                        changed = true;
                    }
                    Err(error) => self
                        .errors
                        .push(format!("{monitor}: slayt açılamadı: {error:#}")),
                }
            }
        }
        if changed {
            gpu.commit()?;
        }
        Ok(())
    }

    pub fn media_event(&mut self, generation: usize, event: u32) {
        for (name, background) in &mut self.backgrounds {
            if !background
                .video
                .as_ref()
                .is_some_and(|v| v.generation == generation)
            {
                continue;
            }
            if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
                let code = unsafe {
                    background
                        .video
                        .as_ref()
                        .unwrap()
                        .engine
                        .GetError()
                        .map(|e| e.GetErrorCode())
                        .unwrap_or(0)
                };
                self.errors.push(format!("{name}: Video oynatılamadı (Media Foundation kodu {code}). Dosyayı ve Windows codec desteğini kontrol edin."));
                background.video.take();
            } else if event == MF_MEDIA_ENGINE_EVENT_CANPLAY.0 as u32
                || event == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 as u32
            {
                if event == MF_MEDIA_ENGINE_EVENT_CANPLAY.0 as u32
                    && !unsafe {
                        background
                            .video
                            .as_ref()
                            .unwrap()
                            .engine
                            .HasVideo()
                            .as_bool()
                    }
                {
                    self.errors
                        .push(format!("{name}: Seçilen dosyada video izi yok."));
                    background.video.take();
                    break;
                }
                let video = background.video.as_mut().unwrap();
                video.ready = event == MF_MEDIA_ENGINE_EVENT_CANPLAY.0 as u32 || video.ready;
                if let Err(error) = video.fit(&background.source, background.position) {
                    self.errors
                        .push(format!("{name}: video yerleşimi: {error:#}"));
                }
            }
            break;
        }
    }
}

fn resolve(directory: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        directory.join(path)
    }
}

fn load_image(gpu: &Gpu, path: &Path, bounds: Rect, fit: WallpaperFit) -> Result<ID2D1Bitmap1> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let frame = factory
            .CreateDecoderFromFilename(
                PCWSTR(path.as_ptr()),
                None,
                windows::Win32::Foundation::GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )?
            .GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        ensure!(
            w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 64_000_000,
            "Image exceeds the 64 megapixel limit"
        );
        let mut source: IWICBitmapSource = frame.cast()?;
        if fit == WallpaperFit::Center {
            let cw = w.min(bounds.width.max(1) as u32);
            let ch = h.min(bounds.height.max(1) as u32);
            let clip = factory.CreateBitmapClipper()?;
            clip.Initialize(
                &source,
                &WICRect {
                    X: ((w - cw) / 2) as i32,
                    Y: ((h - ch) / 2) as i32,
                    Width: cw as i32,
                    Height: ch as i32,
                },
            )?;
            source = clip.cast()?;
            w = cw;
            h = ch;
        }
        let ratio = if fit == WallpaperFit::Fit {
            (bounds.width as f64 / w as f64).min(bounds.height as f64 / h as f64)
        } else {
            (bounds.width as f64 / w as f64).max(bounds.height as f64 / h as f64)
        };
        let scale = ratio
            .min(1.0)
            .min(gpu.context.GetMaximumBitmapSize() as f64 / w.max(h) as f64);
        if scale < 1.0 {
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(
                &source,
                (w as f64 * scale).round().max(1.0) as u32,
                (h as f64 * scale).round().max(1.0) as u32,
                WICBitmapInterpolationModeFant,
            )?;
            source = scaler.cast()?;
        }
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &source,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        Ok(gpu.context.CreateBitmapFromWicBitmap(&converter, None)?)
    }
}

fn paint(gpu: &Gpu, background: &Background) -> Result<()> {
    let rgb = parse_color(&background.source.color)?;
    gpu.draw(&background.canvas, |context| {
        unsafe {
            let brush = context.CreateSolidColorBrush(&color(rgb, 1.0), None)?;
            context.FillRectangle(
                &box_rect(
                    0.0,
                    0.0,
                    background.position.width as f32,
                    background.position.height as f32,
                ),
                &brush,
            );
            if let Some(bitmap) = &background.image {
                let size = bitmap.GetPixelSize();
                let (dest, crop) = placement(
                    size.width as f32,
                    size.height as f32,
                    background.position.width as f32,
                    background.position.height as f32,
                    background.source.fit,
                );
                context.DrawBitmap(
                    bitmap,
                    Some(&dest),
                    1.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    Some(&crop),
                    None,
                );
            }
        }
        Ok(())
    })
}

fn placement(
    w: f32,
    h: f32,
    width: f32,
    height: f32,
    fit: WallpaperFit,
) -> (D2D_RECT_F, D2D_RECT_F) {
    let mut dest = box_rect(0.0, 0.0, width, height);
    let mut crop = box_rect(0.0, 0.0, w, h);
    match fit {
        WallpaperFit::Fill => {
            let scale = (width / w).max(height / h);
            let (cw, ch) = (width / scale, height / scale);
            crop = box_rect((w - cw) / 2.0, (h - ch) / 2.0, cw, ch);
        }
        WallpaperFit::Fit => {
            let scale = (width / w).min(height / h);
            dest = box_rect(
                (width - w * scale) / 2.0,
                (height - h * scale) / 2.0,
                w * scale,
                h * scale,
            );
        }
        WallpaperFit::Center => {
            let cw = w.min(width);
            let ch = h.min(height);
            dest = box_rect((width - cw) / 2.0, (height - ch) / 2.0, cw, ch);
            crop = box_rect((w - cw) / 2.0, (h - ch) / 2.0, cw, ch);
        }
        WallpaperFit::Stretch => {}
    }
    (dest, crop)
}

unsafe fn place_background(hwnd: HWND, r: Rect) {
    unsafe extern "system" fn find(hwnd: HWND, data: LPARAM) -> i32 {
        unsafe {
            if !FindWindowExW(hwnd, null_mut(), wide("SHELLDLL_DefView").as_ptr(), null()).is_null()
            {
                *(data as *mut HWND) = hwnd;
                return 0;
            }
        }
        1
    }
    unsafe {
        // Own top-level desktop surface; no Explorer process termination, shell
        // registry changes, undocumented messages, injection, or reparenting.
        let mut desktop: HWND = null_mut();
        EnumWindows(Some(find), &mut desktop as *mut HWND as isize);
        if desktop.is_null() {
            desktop = GetShellWindow();
        }
        let before = if desktop.is_null() {
            HWND_BOTTOM
        } else {
            GetWindow(desktop, GW_HWNDPREV)
        };
        SetWindowPos(
            hwnd,
            before,
            r.x,
            r.y,
            r.width,
            r.height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | if before == hwnd { SWP_NOZORDER } else { 0 },
        );
    }
}
