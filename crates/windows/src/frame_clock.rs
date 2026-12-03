use crate::{WM_FRAME, wide};
use anyhow::{Result, ensure};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows::Win32::Graphics::Dxgi::*;
use windows_sys::Win32::{
    Foundation::*,
    System::{LibraryLoader::*, Threading::*},
    UI::WindowsAndMessaging::PostMessageW,
};

#[derive(Default)]
struct State {
    active: bool,
    fps: u32,
    monitors: Vec<String>,
}
struct Shared {
    state: Mutex<State>,
    wake: OwnedHandle,
    stop: OwnedHandle,
    pending: AtomicBool,
}
pub struct FrameClock {
    shared: Arc<Shared>,
}
impl FrameClock {
    pub fn new(target: HWND) -> Result<Self> {
        unsafe {
            let wake = CreateEventW(null(), 0, 0, null());
            ensure!(!wake.is_null(), "create frame wake event");
            let wake = OwnedHandle::from_raw_handle(wake);
            let stop = CreateEventW(null(), 1, 0, null());
            ensure!(!stop.is_null(), "create frame stop event");
            let shared = Arc::new(Shared {
                state: Mutex::new(State::default()),
                wake,
                stop: OwnedHandle::from_raw_handle(stop),
                pending: AtomicBool::new(false),
            });
            let work = shared.clone();
            let target = target as usize;
            std::thread::spawn(move || run(work, target));
            Ok(Self { shared })
        }
    }
    pub fn configure(&self, active: bool, fps: u32, monitors: Vec<String>) {
        if let Ok(mut state) = self.shared.state.lock() {
            if state.active == active && state.fps == fps && state.monitors == monitors {
                return;
            }
            *state = State {
                active,
                fps: fps.clamp(15, 240),
                monitors,
            };
            unsafe {
                SetEvent(self.shared.wake.as_raw_handle());
            }
        }
    }
    pub fn acknowledge(&self) {
        self.shared.pending.store(false, Ordering::Release);
    }
}
impl Drop for FrameClock {
    fn drop(&mut self) {
        unsafe {
            SetEvent(self.shared.stop.as_raw_handle());
            SetEvent(self.shared.wake.as_raw_handle());
        }
    }
}

fn output(names: &[String]) -> Option<IDXGIOutput> {
    unsafe {
        let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
        let mut adapter_index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
            adapter_index += 1;
            let mut index = 0;
            while let Ok(output) = adapter.EnumOutputs(index) {
                index += 1;
                let description = output.GetDesc().ok()?;
                let count = description
                    .DeviceName
                    .iter()
                    .position(|n| *n == 0)
                    .unwrap_or(description.DeviceName.len());
                if names
                    .iter()
                    .any(|name| *name == String::from_utf16_lossy(&description.DeviceName[..count]))
                {
                    return Some(output);
                }
            }
        }
        None
    }
}
fn run(shared: Arc<Shared>, target: usize) {
    unsafe {
        let handles = [shared.stop.as_raw_handle(), shared.wake.as_raw_handle()];
        let module = LoadLibraryExW(
            wide("dcomp.dll").as_ptr(),
            null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        type Clock = unsafe extern "system" fn(u32, *const HANDLE, u32) -> u32;
        let compositor: Option<Clock> = if module.is_null() {
            None
        } else {
            GetProcAddress(
                module,
                c"DCompositionWaitForCompositorClock".as_ptr() as *const u8,
            )
            .map(|p| std::mem::transmute(p))
        };
        let mut names = Vec::new();
        let mut display = None;
        let mut previous = Instant::now();
        loop {
            if WaitForSingleObject(handles[0], 0) == WAIT_OBJECT_0 {
                break;
            }
            let (active, fps, monitors) = match shared.state.lock() {
                Ok(s) => (s.active, s.fps.max(15), s.monitors.clone()),
                Err(_) => break,
            };
            if !active {
                if WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) == WAIT_OBJECT_0 {
                    break;
                }
                previous = Instant::now();
                continue;
            }
            if names != monitors {
                names = monitors;
                display = output(&names);
            }
            let start = Instant::now();
            let paced = if let Some(clock) = compositor {
                clock(2, handles.as_ptr(), 100) == 0
            } else {
                display
                    .as_ref()
                    .is_some_and(|display| display.WaitForVBlank().is_ok())
            };
            if !paced || start.elapsed() < Duration::from_millis(1) {
                if WaitForMultipleObjects(2, handles.as_ptr(), 0, 4) == WAIT_OBJECT_0 {
                    break;
                }
            }
            let interval = Duration::from_secs_f64(1.0 / fps as f64);
            if let Some(remaining) = interval.checked_sub(previous.elapsed()) {
                if WaitForMultipleObjects(
                    2,
                    handles.as_ptr(),
                    0,
                    remaining.as_millis().max(1) as u32,
                ) == WAIT_OBJECT_0
                {
                    break;
                }
            }
            if WaitForSingleObject(handles[0], 0) == WAIT_OBJECT_0 {
                break;
            }
            previous = Instant::now();
            if !shared.pending.swap(true, Ordering::AcqRel)
                && PostMessageW(target as HWND, WM_FRAME, 0, 0) == 0
            {
                break;
            }
        }
        if !module.is_null() {
            FreeLibrary(module);
        }
    }
}
