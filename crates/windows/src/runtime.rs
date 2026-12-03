use std::{
    path::Path,
    ptr::{null, null_mut},
    sync::atomic::{AtomicUsize, Ordering},
    thread::JoinHandle,
};

use anyhow::{Result, bail, ensure};
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::*,
    System::{Console::*, LibraryLoader::*, Threading::*},
    UI::{Accessibility::*, WindowsAndMessaging::*},
};

use crate::{last_error, wide};

pub const WM_EVENT: u32 = WM_APP + 1;
pub const WM_ACTION: u32 = WM_APP + 2;
pub const WM_CONFIG: u32 = WM_APP + 3;
pub const WM_SURFACE: u32 = WM_APP + 4;
pub const WM_MONITORS: u32 = WM_APP + 5;
pub const WM_OPEN_SETTINGS: u32 = WM_APP + 6;
pub const WM_SETTINGS: u32 = WM_APP + 7;
pub const WM_WALLPAPER: u32 = WM_APP + 8;
pub const TIMER_WALLPAPER: usize = 4;
pub const WM_SERVICE: u32 = WM_APP + 9;
pub const WM_PANEL: u32 = WM_APP + 10;
pub const WM_FRAME: u32 = WM_APP + 11;
pub const WM_POINTER: u32 = WM_APP + 12;
pub const WM_CAPTURE: u32 = WM_APP + 13;
pub const WM_DIALOG_RESULT: u32 = WM_APP + 14;
pub const TIMER_FOCUS: usize = 5;
pub const TIMER_STATUS: usize = 6;
pub const TIMER_ANIMATION: usize = 1;
pub const TIMER_CONFIG: usize = 2;
pub const TIMER_CLOCK: usize = 3;

static EVENT_TARGET: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static DEFERRED: std::cell::RefCell<std::collections::VecDeque<MSG>> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
}

// Common file/color dialogs and MessageBox run nested native message pumps.
// Retain control messages dispatched there for the application's main loop;
// never re-enter its mutably borrowed settings state from a window procedure.
pub fn deferred_message() -> Option<MSG> {
    DEFERRED.with(|queue| queue.borrow_mut().pop_front())
}

fn defer_message(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) {
    DEFERRED.with(|queue| {
        let mut queue = queue.borrow_mut();
        if message == WM_TIMER && queue.iter().any(|m| m.message == WM_TIMER && m.wParam == w) {
            return;
        }
        queue.push_back(MSG {
            hwnd,
            message,
            wParam: w,
            lParam: l,
            ..Default::default()
        });
    });
}

pub struct Instance(HANDLE);
impl Instance {
    pub fn acquire() -> Result<Self> {
        unsafe {
            let mutex = CreateMutexW(null(), 0, wide("Local\\Hyprsill.WindowManager.v1").as_ptr());
            ensure!(!mutex.is_null(), "cannot create single-instance mutex");
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(mutex);
                bail!("Hyprsill is already running in this session");
            }
            Ok(Self(mutex))
        }
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

unsafe extern "system" fn event_callback(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if hwnd.is_null() || object != OBJID_WINDOW || child != 0 {
        return;
    }
    let target = EVENT_TARGET.load(Ordering::Relaxed) as HWND;
    if !target.is_null() {
        unsafe {
            PostMessageW(target, WM_EVENT, event as usize, hwnd as isize);
        }
    }
}

pub struct EventHooks {
    hooks: Vec<HWINEVENTHOOK>,
}
impl EventHooks {
    pub fn new(target: HWND) -> Result<Self> {
        EVENT_TARGET.store(target as usize, Ordering::Relaxed);
        let mut result = Self { hooks: Vec::new() };
        for (start, end) in [
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        ] {
            let hook = unsafe {
                SetWinEventHook(
                    start,
                    end,
                    null_mut(),
                    Some(event_callback),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            if hook.is_null() {
                bail!(last_error("SetWinEventHook"));
            }
            result.hooks.push(hook);
        }
        Ok(result)
    }
}
impl Drop for EventHooks {
    fn drop(&mut self) {
        EVENT_TARGET.store(0, Ordering::Relaxed);
        for hook in &self.hooks {
            unsafe {
                UnhookWinEvent(*hook);
            }
        }
    }
}

pub struct ControlWindow {
    pub hwnd: HWND,
}
impl ControlWindow {
    pub fn new() -> Result<Self> {
        unsafe extern "system" fn proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            match message {
                WM_EVENT..=WM_DIALOG_RESULT | WM_TIMER | WM_HOTKEY => {
                    defer_message(hwnd, message, w, l);
                    0
                }
                WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED => {
                    unsafe {
                        PostMessageW(hwnd, WM_MONITORS, message as usize, 0);
                    }
                    0
                }
                WM_CLOSE => {
                    unsafe {
                        PostQuitMessage(0);
                    }
                    0
                }
                WM_QUERYENDSESSION => 1,
                WM_ENDSESSION if w != 0 => {
                    unsafe {
                        PostQuitMessage(0);
                    }
                    0
                }
                // The loop receives these as posted messages, not through DispatchMessage.
                _ => unsafe { DefWindowProcW(hwnd, message, w, l) },
            }
        }
        unsafe {
            let name = wide("Hyprsill.Control.v1");
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: name.as_ptr(),
                ..Default::default()
            };
            ensure!(
                RegisterClassW(&class) != 0,
                "cannot register control window"
            );
            // Hidden top-level window receives display/work-area/session broadcasts.
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                name.as_ptr(),
                name.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                bail!(last_error("create control window"));
            }
            Ok(Self { hwnd })
        }
    }
}
impl Drop for ControlWindow {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

pub struct ConfigWatcher {
    stop: HANDLE,
    thread: Option<JoinHandle<()>>,
}
impl ConfigWatcher {
    pub fn new(directory: &Path, target: HWND) -> Result<Self> {
        use std::os::windows::ffi::OsStrExt;
        let path: Vec<u16> = directory.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            let change = FindFirstChangeNotificationW(
                path.as_ptr(),
                0,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_LAST_WRITE
                    | FILE_NOTIFY_CHANGE_SIZE,
            );
            if change == INVALID_HANDLE_VALUE {
                bail!(last_error("watch config directory"));
            }
            let stop = CreateEventW(null(), 1, 0, null());
            if stop.is_null() {
                FindCloseChangeNotification(change);
                bail!(last_error("create watcher stop event"));
            }
            let stop_id = stop as usize;
            let change_id = change as usize;
            let target_id = target as usize;
            let thread = std::thread::spawn(move || {
                let handles = [stop_id as HANDLE, change_id as HANDLE];
                loop {
                    let status = WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE);
                    if status != WAIT_OBJECT_0 + 1 {
                        break;
                    }
                    PostMessageW(target_id as HWND, WM_CONFIG, 0, 0);
                    if FindNextChangeNotification(change_id as HANDLE) == 0 {
                        break;
                    }
                }
                FindCloseChangeNotification(change_id as HANDLE);
            });
            Ok(Self {
                stop,
                thread: Some(thread),
            })
        }
    }
}
impl Drop for ConfigWatcher {
    fn drop(&mut self) {
        unsafe {
            SetEvent(self.stop);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        unsafe {
            CloseHandle(self.stop);
        }
    }
}

struct ConsoleState {
    target: usize,
    done: std::os::windows::io::OwnedHandle,
}

static CONSOLE_STATE: std::sync::OnceLock<std::sync::Mutex<Option<std::sync::Arc<ConsoleState>>>> =
    std::sync::OnceLock::new();

unsafe extern "system" fn console_handler(event: u32) -> i32 {
    if !matches!(
        event,
        CTRL_C_EVENT
            | CTRL_BREAK_EVENT
            | CTRL_CLOSE_EVENT
            | CTRL_LOGOFF_EVENT
            | CTRL_SHUTDOWN_EVENT
    ) {
        return 0;
    }
    use std::os::windows::io::AsRawHandle;
    let state = CONSOLE_STATE
        .get()
        .and_then(|slot| slot.lock().ok())
        .and_then(|slot| slot.clone());
    let Some(state) = state else {
        return 0;
    };
    unsafe {
        PostMessageW(state.target as HWND, WM_CLOSE, 0, 0);
        if event != CTRL_C_EVENT && event != CTRL_BREAK_EVENT {
            WaitForSingleObject(state.done.as_raw_handle(), 3000);
        }
    }
    1
}

pub struct ConsoleControl {
    state: std::sync::Arc<ConsoleState>,
}
impl ConsoleControl {
    pub fn new(target: HWND) -> Result<Self> {
        use std::os::windows::io::FromRawHandle;
        unsafe {
            let done = CreateEventW(null(), 1, 0, null());
            if done.is_null() {
                bail!(last_error("create cleanup completion event"));
            }
            let state = std::sync::Arc::new(ConsoleState {
                target: target as usize,
                done: std::os::windows::io::OwnedHandle::from_raw_handle(done),
            });
            let slot = CONSOLE_STATE.get_or_init(|| std::sync::Mutex::new(None));
            *slot
                .lock()
                .map_err(|_| anyhow::anyhow!("console state poisoned"))? = Some(state.clone());
            if SetConsoleCtrlHandler(Some(console_handler), 1) == 0 {
                if let Ok(mut slot) = slot.lock() {
                    slot.take();
                }
                bail!(last_error("install console shutdown handler"));
            }
            Ok(Self { state })
        }
    }
}
impl Drop for ConsoleControl {
    fn drop(&mut self) {
        use std::os::windows::io::AsRawHandle;
        unsafe {
            SetEvent(self.state.done.as_raw_handle());
            SetConsoleCtrlHandler(Some(console_handler), 0);
        }
        if let Some(mut slot) = CONSOLE_STATE.get().and_then(|slot| slot.lock().ok()) {
            slot.take();
        }
        // An in-flight callback owns an Arc, keeping the event alive until its wait ends.
    }
}
