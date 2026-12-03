use crate::{WM_POINTER, window_id};
use anyhow::{Result, ensure};
use hyprsill_core::{InputSettings, WindowId};
use std::{
    collections::BTreeSet,
    collections::VecDeque,
    ptr::null_mut,
    sync::{Mutex, OnceLock},
};
use windows_sys::Win32::{
    Foundation::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

#[derive(Clone, Copy)]
pub enum PointerEvent {
    Begin {
        id: WindowId,
        x: i32,
        y: i32,
        resize: bool,
    },
    Move {
        x: i32,
        y: i32,
    },
    End {
        x: i32,
        y: i32,
    },
    Hover(WindowId),
}
#[derive(Default)]
struct State {
    target: usize,
    managed: BTreeSet<WindowId>,
    enabled: bool,
    follow: bool,
    gesture: Option<bool>,
    queue: VecDeque<PointerEvent>,
    pending: bool,
    last_hover: WindowId,
}
fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(State::default()))
}
unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code < 0 {
        return unsafe { CallNextHookEx(null_mut(), code, w, l) };
    }
    let event = unsafe { &*(l as *const MSLLHOOKSTRUCT) };
    if event.flags & LLMHF_INJECTED != 0 {
        return unsafe { CallNextHookEx(null_mut(), code, w, l) };
    }
    let mut consume = false;
    if let Ok(mut state) = state().lock() {
        let message = w as u32;
        let action = if let Some(resize) = state.gesture {
            if message == WM_MOUSEMOVE {
                consume = true;
                Some(PointerEvent::Move {
                    x: event.pt.x,
                    y: event.pt.y,
                })
            } else if message == if resize { WM_RBUTTONUP } else { WM_LBUTTONUP } {
                consume = true;
                state.gesture = None;
                Some(PointerEvent::End {
                    x: event.pt.x,
                    y: event.pt.y,
                })
            } else {
                None
            }
        } else if state.enabled
            && matches!(message, WM_LBUTTONDOWN | WM_RBUTTONDOWN)
            && unsafe {
                GetAsyncKeyState(VK_LWIN as i32) < 0 || GetAsyncKeyState(VK_RWIN as i32) < 0
            }
        {
            let id = window_id(unsafe { GetAncestor(WindowFromPoint(event.pt), GA_ROOT) });
            if state.managed.contains(&id) {
                consume = true;
                let resize = message == WM_RBUTTONDOWN;
                state.gesture = Some(resize);
                Some(PointerEvent::Begin {
                    id,
                    x: event.pt.x,
                    y: event.pt.y,
                    resize,
                })
            } else {
                None
            }
        } else if state.follow && message == WM_MOUSEMOVE {
            let id = window_id(unsafe { GetAncestor(WindowFromPoint(event.pt), GA_ROOT) });
            if id != state.last_hover {
                state.last_hover = id;
                Some(PointerEvent::Hover(id))
            } else {
                None
            }
        } else {
            None
        };
        if let Some(action) = action {
            if matches!(action, PointerEvent::Move { .. } | PointerEvent::Hover(_))
                && state.queue.back().is_some_and(|old| {
                    std::mem::discriminant(old) == std::mem::discriminant(&action)
                })
            {
                state.queue.pop_back();
            }
            state.queue.push_back(action);
            if !state.pending {
                state.pending = true;
                unsafe {
                    PostMessageW(state.target as HWND, WM_POINTER, 0, 0);
                }
            }
        }
    }
    if consume {
        1
    } else {
        unsafe { CallNextHookEx(null_mut(), code, w, l) }
    }
}
pub struct Pointer {
    hook: HHOOK,
}
impl Pointer {
    pub fn new(target: HWND) -> Result<Self> {
        state().lock().unwrap().target = target as usize;
        let hook = unsafe {
            SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(hook),
                GetModuleHandleW(std::ptr::null()),
                0,
            )
        };
        ensure!(!hook.is_null(), "install mouse hook");
        Ok(Self { hook })
    }
    pub fn configure(&self, input: &InputSettings, managed: BTreeSet<WindowId>) {
        if let Ok(mut s) = state().lock() {
            s.enabled = input.mouse_bindings;
            s.follow = input.follow_mouse;
            s.managed = managed;
        }
    }
    pub fn drain(&self) -> Vec<PointerEvent> {
        let mut s = state().lock().unwrap();
        s.pending = false;
        s.queue.drain(..).collect()
    }
}
impl Drop for Pointer {
    fn drop(&mut self) {
        unsafe {
            UnhookWindowsHookEx(self.hook);
        }
        if let Ok(mut s) = state().lock() {
            *s = State::default();
        }
    }
}
