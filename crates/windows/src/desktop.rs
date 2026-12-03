use std::{
    ffi::c_void,
    mem::size_of,
    path::Path,
    ptr::{null, null_mut},
};

use anyhow::{Context, Result, bail};
use hyprsill_core::{Monitor, Rect, WindowId};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    System::{LibraryLoader::*, Threading::*},
    UI::WindowsAndMessaging::*,
};

pub fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}
pub fn handle(id: WindowId) -> HWND {
    id as usize as HWND
}
pub fn window_id(hwnd: HWND) -> WindowId {
    hwnd as usize as u64
}
pub fn last_error(context: &str) -> anyhow::Error {
    anyhow::anyhow!("{context}: {}", std::io::Error::last_os_error())
}

pub fn from_win_rect(rect: RECT) -> Rect {
    Rect {
        x: rect.left,
        y: rect.top,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
    }
}
pub fn to_win_rect(rect: Rect) -> RECT {
    RECT {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.width,
        bottom: rect.y + rect.height,
    }
}

pub fn rect(id: WindowId) -> Option<Rect> {
    let mut value = RECT::default();
    unsafe { (GetWindowRect(handle(id), &mut value) != 0).then(|| from_win_rect(value)) }
}

pub fn frame_insets(id: WindowId) -> (i32, i32, i32, i32) {
    let mut frame = RECT::default();
    let Some(outer) = rect(id) else {
        return (0, 0, 0, 0);
    };
    unsafe {
        if DwmGetWindowAttribute(
            handle(id),
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut frame as *mut _ as *mut c_void,
            size_of::<RECT>() as u32,
        ) >= 0
        {
            return (
                frame.left - outer.x,
                frame.top - outer.y,
                outer.x + outer.width - frame.right,
                outer.y + outer.height - frame.bottom,
            );
        }
    }
    (0, 0, 0, 0)
}

#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub id: WindowId,
    pub title: String,
    pub class: String,
    pub process: String,
    pub monitor: String,
    pub rect: Rect,
    pub floating: bool,
}

pub fn title(id: WindowId) -> String {
    let mut buf = [0u16; 1024];
    let count = unsafe { GetWindowTextW(handle(id), buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..count.max(0) as usize])
}

pub fn class_name(id: WindowId) -> String {
    let mut buf = [0u16; 256];
    let count = unsafe { GetClassNameW(handle(id), buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..count.max(0) as usize])
}

pub fn process_identity(id: WindowId) -> Option<(u32, u64, String)> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(handle(id), &mut pid);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let ok = GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user);
        let mut buf = [0u16; 32768];
        let mut len = buf.len() as u32;
        let path_ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 || path_ok == 0 {
            return None;
        }
        Some((
            pid,
            (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime),
            String::from_utf16_lossy(&buf[..len as usize]),
        ))
    }
}

pub fn process_signature(id: WindowId) -> Option<(u32, u64)> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(handle(id), &mut pid);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let ok = GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user);
        CloseHandle(process);
        (ok != 0).then_some((
            pid,
            (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime),
        ))
    }
}

pub fn is_cloaked(id: WindowId) -> bool {
    let mut value: u32 = 0;
    unsafe {
        DwmGetWindowAttribute(
            handle(id),
            DWMWA_CLOAKED as u32,
            &mut value as *mut _ as *mut c_void,
            size_of::<u32>() as u32,
        ) >= 0
            && value != 0
    }
}

pub fn inspect(id: WindowId) -> Option<WindowInfo> {
    unsafe {
        let hwnd = handle(id);
        if hwnd == windows_sys::Win32::System::Console::GetConsoleWindow()
            || IsWindow(hwnd) == 0
            || IsWindowVisible(hwnd) == 0
            || GetAncestor(hwnd, GA_ROOT) != hwnd
            || is_cloaked(id)
        {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == GetCurrentProcessId() || IsIconic(hwnd) != 0 {
            return None;
        }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if style & WS_CHILD != 0 || ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 {
            return None;
        }
        let class = class_name(id);
        if matches!(
            class.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Windows.UI.Core.CoreWindow"
                | "MultitaskingViewFrame"
                | "ForegroundStaging"
                | "ApplicationManager_DesktopShellWindow"
                | "#32768"
                | "tooltips_class32"
                | "SysShadow"
                | "Xaml_WindowedPopupClass"
        ) {
            return None;
        }
        let title = title(id);
        if title.is_empty() {
            return None;
        }
        let (_, _, path) = process_identity(id)?;
        let process = Path::new(&path).file_name()?.to_string_lossy().into_owned();
        let monitor = monitor_name(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST))?;
        let floating =
            !GetWindow(hwnd, GW_OWNER).is_null() || class == "#32770" || style & WS_THICKFRAME == 0;
        Some(WindowInfo {
            id,
            title,
            class,
            process,
            monitor,
            rect: rect(id)?,
            floating,
        })
    }
}

pub fn enumerate_windows() -> Vec<WindowId> {
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> i32 {
        // EnumWindows invokes this synchronously while the vector is exclusively borrowed.
        unsafe {
            (&mut *(data as *mut Vec<WindowId>)).push(window_id(hwnd));
        }
        1
    }
    let mut ids = Vec::new();
    unsafe {
        EnumWindows(Some(visit), &mut ids as *mut _ as LPARAM);
    }
    ids
}

pub fn monitor_name(monitor: HMONITOR) -> Option<String> {
    let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(monitor, &mut info as *mut _ as *mut MONITORINFO) } == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(
        &info.szDevice[..info
            .szDevice
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(info.szDevice.len())],
    ))
}

pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn visit(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
        unsafe {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut info) != 0 {
                if let Some(name) = monitor_name(monitor) {
                    (&mut *(data as *mut Vec<Monitor>)).push(Monitor {
                        name,
                        bounds: from_win_rect(info.rcMonitor),
                        work: from_win_rect(info.rcWork),
                        dpi: monitor_dpi(monitor),
                        primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
                        active_workspace: 1,
                    });
                }
            }
        }
        1
    }
    let mut output: Vec<Monitor> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(visit),
            &mut output as *mut _ as LPARAM,
        );
    }
    output.sort_by_key(|m| !m.primary);
    output
}

unsafe fn monitor_dpi(monitor: HMONITOR) -> u32 {
    unsafe {
        let lib = LoadLibraryW(wide("shcore.dll").as_ptr());
        if lib.is_null() {
            return 96;
        }
        let proc = GetProcAddress(lib, c"GetDpiForMonitor".as_ptr() as *const u8);
        let mut x = 96;
        let mut y = 96;
        if let Some(proc) = proc {
            let call: unsafe extern "system" fn(HMONITOR, i32, *mut u32, *mut u32) -> i32 =
                std::mem::transmute(proc);
            if call(monitor, 0, &mut x, &mut y) < 0 {
                x = 96;
            }
        }
        FreeLibrary(lib);
        x.max(96)
    }
}

pub fn window_dpi(hwnd: HWND) -> u32 {
    unsafe { monitor_dpi(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)) }
}

pub fn set_dpi_awareness() {
    unsafe {
        let user = GetModuleHandleW(wide("user32.dll").as_ptr());
        if let Some(proc) =
            GetProcAddress(user, c"SetProcessDpiAwarenessContext".as_ptr() as *const u8)
        {
            let call: unsafe extern "system" fn(isize) -> i32 = std::mem::transmute(proc);
            if call(-4) != 0 {
                return;
            } // PER_MONITOR_AWARE_V2, available since Windows 10 1703.
        }
        let lib = LoadLibraryW(wide("shcore.dll").as_ptr());
        if !lib.is_null() {
            if let Some(proc) = GetProcAddress(lib, c"SetProcessDpiAwareness".as_ptr() as *const u8)
            {
                let call: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(proc);
                let _ = call(2); // PER_MONITOR_DPI_AWARE, supported by Windows 10 1507.
            }
            FreeLibrary(lib);
        }
    }
}

pub fn place_windows(positions: &[(WindowId, Rect)]) -> Result<()> {
    // DeferWindowPos requires a common parent. GetParent would return the owner
    // for an owned top-level window, so use GA_PARENT to obtain the real parent.
    let mut groups = std::collections::BTreeMap::<usize, Vec<(WindowId, Rect)>>::new();
    unsafe {
        for &(id, rect) in positions {
            if IsWindow(handle(id)) != 0 {
                let parent = GetAncestor(handle(id), GA_PARENT) as usize;
                groups.entry(parent).or_default().push((id, rect));
            }
        }
    }
    for group in groups.values() {
        if let Err(batch_error) = place_batch(group) {
            // A window can disappear between enumeration and batch submission.
            // A failed DeferWindowPos invalidates the batch; never EndDefer it.
            // Retry independently, preserving non-blocking cross-thread behavior
            // through the flag supported by SetWindowPos, rather than DeferWindowPos.
            static FALLBACK_WARNING: std::sync::Once = std::sync::Once::new();
            FALLBACK_WARNING.call_once(|| {
                eprintln!(
                    "Batch positioning unavailable; retrying windows individually: {batch_error:#}"
                );
            });
            for &(id, r) in group {
                unsafe {
                    if IsWindow(handle(id)) == 0 {
                        continue;
                    }
                    if SetWindowPos(
                        handle(id),
                        null_mut(),
                        r.x,
                        r.y,
                        r.width,
                        r.height,
                        SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
                    ) == 0
                    {
                        let error = last_error("SetWindowPos");
                        if IsWindow(handle(id)) == 0 {
                            continue;
                        }
                        return Err(error).with_context(|| format!(
                            "position window {id:#x} at ({}, {}) {}x{} after batch failure: {batch_error:#}",
                            r.x, r.y, r.width, r.height,
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

fn place_batch(positions: &[(WindowId, Rect)]) -> Result<()> {
    unsafe {
        let mut batch = BeginDeferWindowPos(positions.len() as i32);
        if batch.is_null() {
            bail!(last_error("BeginDeferWindowPos"));
        }
        for &(id, r) in positions {
            batch = DeferWindowPos(
                batch,
                handle(id),
                null_mut(),
                r.x,
                r.y,
                r.width,
                r.height,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
            );
            if batch.is_null() {
                return Err(last_error("DeferWindowPos")).with_context(|| {
                    format!(
                        "batch window {id:#x} at ({}, {}) {}x{}",
                        r.x, r.y, r.width, r.height,
                    )
                });
            }
        }
        if EndDeferWindowPos(batch) == 0 {
            bail!(last_error("EndDeferWindowPos"));
        }
    }
    Ok(())
}

pub fn focus(id: WindowId) -> bool {
    unsafe { SetForegroundWindow(handle(id)) != 0 }
}
pub fn foreground() -> WindowId {
    unsafe { window_id(GetForegroundWindow()) }
}
pub fn exists(id: WindowId) -> bool {
    unsafe { IsWindow(handle(id)) != 0 }
}
pub fn minimized(id: WindowId) -> bool {
    unsafe { IsIconic(handle(id)) != 0 }
}
pub fn visible(id: WindowId) -> bool {
    unsafe { IsWindowVisible(handle(id)) != 0 }
}
pub fn show(id: WindowId, show: bool) {
    unsafe {
        ShowWindowAsync(handle(id), if show { SW_SHOWNA } else { SW_HIDE });
    }
}
pub fn close(id: WindowId) {
    unsafe {
        PostMessageW(handle(id), WM_CLOSE, 0, 0);
    }
}

pub fn set_borderless(
    id: WindowId,
    original_style: u32,
    tiled: bool,
    fullscreen: bool,
) -> Result<()> {
    unsafe {
        let current = GetWindowLongPtrW(handle(id), GWL_STYLE) as u32;
        let mask = WS_CAPTION | WS_THICKFRAME;
        // Visibility/minimize/maximize bits belong to the application and must not
        // be replayed from the startup snapshot while switching workspaces.
        let restored = (current & !mask) | (original_style & mask);
        let desired = if fullscreen {
            restored & !mask
        } else if tiled {
            restored & !WS_CAPTION
        } else {
            restored
        };
        if current != desired {
            SetLastError(0);
            let previous = SetWindowLongPtrW(handle(id), GWL_STYLE, desired as isize);
            if previous == 0 && GetLastError() != 0 {
                bail!(last_error("set window style"));
            }
            if SetWindowPos(
                handle(id),
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE
                    | SWP_NOSIZE
                    | SWP_NOZORDER
                    | SWP_NOACTIVATE
                    | SWP_FRAMECHANGED
                    | SWP_ASYNCWINDOWPOS,
            ) == 0
            {
                bail!(last_error("refresh window frame"));
            }
        }
    }
    Ok(())
}

pub fn unmaximize(id: WindowId) -> Result<()> {
    unsafe {
        if IsZoomed(handle(id)) != 0 {
            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if GetWindowPlacement(handle(id), &mut placement) == 0 {
                bail!(last_error("read maximized placement"));
            }
            placement.showCmd = SW_SHOWNOACTIVATE as u32;
            placement.flags |= WPF_ASYNCWINDOWPLACEMENT;
            if SetWindowPlacement(handle(id), &placement) == 0 {
                bail!(last_error("restore maximized window for tiling"));
            }
        }
    }
    Ok(())
}

pub fn cursor_monitor() -> Option<String> {
    let mut point = POINT::default();
    unsafe {
        GetCursorPos(&mut point);
        monitor_name(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST))
    }
}

pub fn window_monitor(id: WindowId) -> Option<String> {
    unsafe { monitor_name(MonitorFromWindow(handle(id), MONITOR_DEFAULTTONEAREST)) }
}

pub fn ensure_parent(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path.parent().context("missing parent directory")?)
        .context("create application directory")
}
