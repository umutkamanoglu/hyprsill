use crate::{WM_SERVICE, wide};
use anyhow::{Result, ensure};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};
use windows::{
    Win32::{
        Foundation::SIZE,
        Media::{Audio::Endpoints::*, Audio::*},
        Networking::NetworkListManager::*,
        System::Com::*,
        UI::Shell::*,
    },
    core::PCWSTR,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::*},
};

#[derive(Clone, Debug)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub detail: String,
}
#[derive(Clone, Debug)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}
#[derive(Clone, Debug, Default)]
pub struct SystemStatus {
    pub volume: Option<f32>,
    pub muted: bool,
    pub battery: Option<u8>,
    pub on_battery: bool,
    pub connected: bool,
}

pub enum ServiceJob {
    Catalog,
    Asset {
        key: String,
        path: String,
        thumbnail: bool,
    },
    Status,
    Volume(f32),
    Mute(bool),
    Launch(AppEntry),
    Stop,
}
pub enum ServiceResult {
    Catalog(Vec<AppEntry>),
    Asset { key: String, image: Pixels },
    Status(SystemStatus),
    Launched(String),
    Error(String),
}
pub struct DesktopServices {
    jobs: Sender<ServiceJob>,
    results: Receiver<ServiceResult>,
}
impl DesktopServices {
    pub fn new(target: HWND) -> Self {
        let (jobs, work) = mpsc::channel();
        let (reply, results) = mpsc::channel();
        let target = target as usize;
        thread::spawn(move || {
            let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
            if !initialized {
                let _ = reply.send(ServiceResult::Error(
                    "Masaüstü servisleri başlatılamadı".into(),
                ));
                unsafe {
                    PostMessageW(target as HWND, WM_SERVICE, 0, 0);
                }
                return;
            }
            while let Ok(job) = work.recv() {
                let result = match job {
                    ServiceJob::Stop => break,
                    ServiceJob::Catalog => catalog().map(ServiceResult::Catalog),
                    ServiceJob::Asset {
                        key,
                        path,
                        thumbnail,
                    } => asset(&path, thumbnail).map(|image| ServiceResult::Asset { key, image }),
                    ServiceJob::Status => Ok(ServiceResult::Status(status())),
                    ServiceJob::Volume(volume) => endpoint().and_then(|endpoint| unsafe {
                        endpoint.SetMasterVolumeLevelScalar(volume.clamp(0.0, 1.0), null())?;
                        Ok(ServiceResult::Status(status()))
                    }),
                    ServiceJob::Mute(muted) => endpoint().and_then(|endpoint| unsafe {
                        endpoint.SetMute(muted, null())?;
                        Ok(ServiceResult::Status(status()))
                    }),
                    ServiceJob::Launch(entry) => {
                        let code = unsafe {
                            ShellExecuteW(
                                null_mut(),
                                wide("open").as_ptr(),
                                wide(&entry.path).as_ptr(),
                                null(),
                                null(),
                                SW_SHOWNORMAL,
                            )
                        } as isize;
                        if code > 32 {
                            Ok(ServiceResult::Launched(entry.id))
                        } else {
                            Err(anyhow::anyhow!(
                                "{} açılamadı (ShellExecute {code})",
                                entry.name
                            ))
                        }
                    }
                };
                // Asset failures are ordinary (a shortcut may have no icon). Keep
                // its neutral symbol rather than reporting a modal error.
                let response = match result {
                    Ok(result) => result,
                    Err(error) => ServiceResult::Error(format!("{error:#}")),
                };
                if reply.send(response).is_err() {
                    break;
                }
                unsafe {
                    PostMessageW(target as HWND, WM_SERVICE, 0, 0);
                }
            }
            unsafe {
                CoUninitialize();
            }
        });
        Self { jobs, results }
    }
    pub fn request(&self, job: ServiceJob) {
        let _ = self.jobs.send(job);
    }
    pub fn drain(&self) -> Vec<ServiceResult> {
        self.results.try_iter().collect()
    }
}
impl Drop for DesktopServices {
    fn drop(&mut self) {
        let _ = self.jobs.send(ServiceJob::Stop);
    }
}

fn endpoint() -> Result<IAudioEndpointVolume> {
    unsafe {
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)?;
        Ok(devices
            .GetDefaultAudioEndpoint(eRender, eMultimedia)?
            .Activate(CLSCTX_INPROC_SERVER, None)?)
    }
}
fn status() -> SystemStatus {
    let mut result = SystemStatus::default();
    if let Ok(endpoint) = endpoint() {
        unsafe {
            result.volume = endpoint.GetMasterVolumeLevelScalar().ok();
            result.muted = endpoint.GetMute().map(|v| v.as_bool()).unwrap_or(false);
        }
    }
    unsafe {
        let mut power = windows_sys::Win32::System::Power::SYSTEM_POWER_STATUS::default();
        if windows_sys::Win32::System::Power::GetSystemPowerStatus(&mut power) != 0 {
            result.battery = (power.BatteryLifePercent <= 100 && power.BatteryFlag & 128 == 0)
                .then_some(power.BatteryLifePercent);
            result.on_battery = power.ACLineStatus == 0;
        }
        if let Ok(manager) = CoCreateInstance::<_, INetworkListManager>(
            &NetworkListManager,
            None,
            CLSCTX_INPROC_SERVER,
        ) {
            result.connected = manager
                .IsConnectedToInternet()
                .map(|v| v.as_bool())
                .unwrap_or(false);
        }
    }
    result
}

fn catalog() -> Result<Vec<AppEntry>> {
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    for root in [
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .map(|p| p.join("Microsoft/Windows/Start Menu/Programs")),
        std::env::var_os("PROGRAMDATA")
            .map(PathBuf::from)
            .map(|p| p.join("Microsoft/Windows/Start Menu/Programs")),
    ]
    .into_iter()
    .flatten()
    {
        scan(&root, &mut result, &mut seen, 0);
    }
    unsafe {
        if let Ok(folder) =
            SHCreateItemInKnownFolder::<_, IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
        {
            if let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) {
                loop {
                    let mut item = None;
                    let mut count = 0;
                    if items
                        .Next(std::slice::from_mut(&mut item), Some(&mut count))
                        .is_err()
                        || count == 0
                    {
                        break;
                    }
                    let Some(item) = item else {
                        break;
                    };
                    if let (Ok(name), Ok(path)) = (
                        item.GetDisplayName(SIGDN_NORMALDISPLAY),
                        item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING),
                    ) {
                        let name_text = name.to_string().unwrap_or_default();
                        let mut path_text = path.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(name.0 as *const _));
                        CoTaskMemFree(Some(path.0 as *const _));
                        if !path_text.starts_with("shell:") && !Path::new(&path_text).is_absolute()
                        {
                            path_text = format!("shell:AppsFolder\\{path_text}");
                        }
                        // DesktopAbsoluteParsing can return the AppsFolder CLSID path;
                        // ShellExecute accepts this shell namespace parsing name.
                        let id = path_text.to_lowercase();
                        if !name_text.is_empty() && !path_text.is_empty() && seen.insert(id.clone())
                        {
                            result.push(AppEntry {
                                id,
                                name: name_text,
                                path: path_text,
                                detail: "Windows uygulaması".into(),
                            });
                        }
                    }
                    if result.len() >= 5000 {
                        break;
                    }
                }
            }
        }
    }
    result.sort_by_key(|e| e.name.to_lowercase());
    Ok(result)
}
fn scan(root: &Path, result: &mut Vec<AppEntry>, seen: &mut BTreeSet<String>, depth: u8) {
    if depth > 12 || result.len() >= 5000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        let path = entry.path();
        if kind.is_dir() {
            scan(&path, result, seen, depth + 1);
        } else if path.extension().is_some_and(|ext| {
            ext.eq_ignore_ascii_case("lnk") || ext.eq_ignore_ascii_case("appref-ms")
        }) {
            let path = path.to_string_lossy().into_owned();
            let id = path.to_lowercase();
            if seen.insert(id.clone()) {
                result.push(AppEntry {
                    id,
                    name: entry
                        .path()
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    path,
                    detail: "Başlat menüsü".into(),
                });
            }
        }
    }
}

fn asset(path: &str, thumbnail: bool) -> Result<Pixels> {
    unsafe {
        let path = wide(path);
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None)?;
        let bitmap = item.GetImage(
            SIZE { cx: 64, cy: 64 },
            if thumbnail {
                SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK
            } else {
                SIIGBF_ICONONLY
            },
        )?;
        struct Bitmap(HBITMAP);
        impl Drop for Bitmap {
            fn drop(&mut self) {
                unsafe {
                    DeleteObject(self.0);
                }
            }
        }
        let bitmap = Bitmap(bitmap.0);
        let mut info = BITMAP::default();
        ensure!(
            GetObjectW(
                bitmap.0,
                std::mem::size_of::<BITMAP>() as i32,
                &mut info as *mut _ as *mut _
            ) != 0,
            "read shell image size"
        );
        let (width, height) = (info.bmWidth, info.bmHeight.abs());
        ensure!(
            width > 0 && height > 0 && width <= 1024 && height <= 1024,
            "invalid shell thumbnail size"
        );
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = GetDC(null_mut());
        let copied = GetDIBits(
            dc,
            bitmap.0,
            0,
            height as u32,
            pixels.as_mut_ptr() as *mut _,
            &mut header,
            DIB_RGB_COLORS,
        );
        ReleaseDC(null_mut(), dc);
        ensure!(copied == height, "read shell image pixels");
        if pixels.chunks_exact(4).all(|p| p[3] == 0) {
            for p in pixels.chunks_exact_mut(4) {
                p[3] = 255;
            }
        }
        Ok(Pixels {
            width: width as u32,
            height: height as u32,
            data: pixels,
        })
    }
}

pub fn desktop_wallpaper() -> Option<String> {
    let mut path = vec![0u16; 32768];
    if unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            path.len() as u32,
            path.as_mut_ptr() as *mut _,
            0,
        )
    } == 0
    {
        return None;
    }
    let count = path.iter().position(|c| *c == 0).unwrap_or(0);
    (count > 0).then(|| String::from_utf16_lossy(&path[..count]))
}

pub fn palette_seed(pixels: &Pixels) -> Option<[f32; 3]> {
    let mut weights = [0.0f32; 4096];
    for p in pixels.data.chunks_exact(4) {
        if p[3] < 128 {
            continue;
        }
        let c = [
            p[2] as f32 / p[3] as f32,
            p[1] as f32 / p[3] as f32,
            p[0] as f32 / p[3] as f32,
        ];
        let max = c[0].max(c[1]).max(c[2]);
        let min = c[0].min(c[1]).min(c[2]);
        if max < 0.08 || min > 0.92 {
            continue;
        }
        let index = ((c[0] * 15.0).clamp(0.0, 15.0) as usize) << 8
            | ((c[1] * 15.0).clamp(0.0, 15.0) as usize) << 4
            | (c[2] * 15.0).clamp(0.0, 15.0) as usize;
        weights[index] += 0.1 + max - min;
    }
    let (index, weight) = weights
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))?;
    if *weight <= 0.0 {
        return None;
    }
    Some([
        ((index >> 8) & 15) as f32 / 15.0,
        ((index >> 4) & 15) as f32 / 15.0,
        (index & 15) as f32 / 15.0,
    ])
}
