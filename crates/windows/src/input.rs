use std::{
    collections::BTreeSet,
    ptr::null_mut,
    sync::{Mutex, OnceLock},
};

use anyhow::{Result, bail, ensure};
use hyprsill_core::Binding;
use windows_sys::Win32::{
    Foundation::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

use crate::{WM_ACTION, last_error};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Chord {
    pub modifiers: u32,
    pub key: u32,
}

impl Chord {
    pub fn parse(text: &str) -> Result<Self> {
        let mut modifiers = 0;
        let mut key = None;
        for token in text.split('+').map(str::trim) {
            let lower = token.to_ascii_lowercase();
            let modifier = match lower.as_str() {
                "win" | "super" => MOD_WIN,
                "ctrl" | "control" => MOD_CONTROL,
                "alt" => MOD_ALT,
                "shift" => MOD_SHIFT,
                _ => 0,
            };
            if modifier != 0 {
                ensure!(modifiers & modifier == 0, "repeated modifier in {text}");
                modifiers |= modifier;
                continue;
            }
            ensure!(
                key.is_none(),
                "only one non-modifier key is allowed: {text}"
            );
            let value = match lower.as_str() {
                "left" => VK_LEFT,
                "right" => VK_RIGHT,
                "up" => VK_UP,
                "down" => VK_DOWN,
                "return" | "enter" => VK_RETURN,
                "space" => VK_SPACE,
                "escape" | "esc" => VK_ESCAPE,
                "tab" => VK_TAB,
                "backspace" => VK_BACK,
                "delete" => VK_DELETE,
                "home" => VK_HOME,
                "end" => VK_END,
                "pageup" => VK_PRIOR,
                "pagedown" => VK_NEXT,
                _ if lower.len() == 1 && lower.as_bytes()[0].is_ascii_alphanumeric() => {
                    lower.as_bytes()[0].to_ascii_uppercase() as u16
                }
                _ if lower.starts_with('f') => {
                    let n: u16 = lower[1..].parse()?;
                    ensure!((1..=24).contains(&n), "function key out of range");
                    VK_F1 + n - 1
                }
                _ => bail!("unknown key: {token}"),
            };
            key = Some(value as u32);
        }
        let key = key.ok_or_else(|| anyhow::anyhow!("missing key: {text}"))?;
        ensure!(modifiers != 0, "global shortcut requires a modifier");
        ensure!(
            !(modifiers & MOD_WIN != 0 && key == b'L' as u32),
            "Win+L is reserved for locking"
        );
        ensure!(
            !(modifiers & (MOD_CONTROL | MOD_ALT) == MOD_CONTROL | MOD_ALT
                && key == VK_DELETE as u32),
            "Ctrl+Alt+Delete is protected"
        );
        Ok(Self { modifiers, key })
    }
}

struct HookState {
    target: usize,
    fallback: Vec<(Chord, usize)>,
    consumed: [bool; 256],
}

static HOOK: OnceLock<Mutex<HookState>> = OnceLock::new();

fn modifiers() -> u32 {
    let down = |key: u16| unsafe { GetAsyncKeyState(key as i32) < 0 };
    (if down(VK_LWIN) || down(VK_RWIN) {
        MOD_WIN
    } else {
        0
    }) | (if down(VK_CONTROL) { MOD_CONTROL } else { 0 })
        | (if down(VK_MENU) { MOD_ALT } else { 0 })
        | (if down(VK_SHIFT) { MOD_SHIFT } else { 0 })
}

unsafe extern "system" fn keyboard_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        // Windows supplies KBDLLHOOKSTRUCT for the duration of this callback.
        let event = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
        if event.flags & LLKHF_INJECTED == 0 && event.vkCode < 256 {
            if let Some(state) = HOOK.get().and_then(|s| s.try_lock().ok()) {
                let mut state = state;
                let key = event.vkCode as usize;
                let down = w as u32 == WM_KEYDOWN || w as u32 == WM_SYSKEYDOWN;
                let up = w as u32 == WM_KEYUP || w as u32 == WM_SYSKEYUP;
                if up && state.consumed[key] {
                    state.consumed[key] = false;
                    return 1;
                }
                if down {
                    if state.consumed[key] {
                        return 1;
                    }
                    let chord = Chord {
                        modifiers: modifiers(),
                        key: event.vkCode,
                    };
                    if let Some((_, index)) =
                        state.fallback.iter().find(|(binding, _)| *binding == chord)
                    {
                        let index = *index;
                        state.consumed[key] = true;
                        unsafe {
                            PostMessageW(state.target as HWND, WM_ACTION, index, 0);
                            // A harmless injected Ctrl tap prevents the shell from treating the
                            // swallowed Win chord as a lone Win press and opening Start.
                            if chord.modifiers & MOD_WIN != 0 && chord.modifiers & MOD_CONTROL == 0
                            {
                                let mut inputs: [INPUT; 2] = std::mem::zeroed();
                                for input in &mut inputs {
                                    input.r#type = INPUT_KEYBOARD;
                                    input.Anonymous.ki.wVk = VK_CONTROL;
                                }
                                inputs[1].Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
                                SendInput(2, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
                            }
                        }
                        return 1;
                    }
                }
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, w, l) }
}

pub fn validate_bindings(bindings: &[Binding]) -> Result<Vec<Chord>> {
    let mut seen = BTreeSet::new();
    bindings
        .iter()
        .map(|binding| {
            let chord = Chord::parse(&binding.keys)?;
            ensure!(seen.insert(chord), "duplicate shortcut: {}", binding.keys);
            binding.action()?;
            Ok(chord)
        })
        .collect()
}

pub fn suppress_start_menu() {
    unsafe {
        if GetAsyncKeyState(VK_CONTROL as i32) < 0 {
            return;
        }
        let mut inputs: [INPUT; 2] = std::mem::zeroed();
        for input in &mut inputs {
            input.r#type = INPUT_KEYBOARD;
            input.Anonymous.ki.wVk = VK_CONTROL;
        }
        inputs[1].Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
        SendInput(2, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    }
}

pub struct Keyboard {
    target: HWND,
    registered: Vec<i32>,
    hook: HHOOK,
}

impl Keyboard {
    pub fn new(target: HWND, bindings: &[Binding]) -> Result<Self> {
        let chords = validate_bindings(bindings)?;
        let mut keyboard = Self {
            target,
            registered: Vec::new(),
            hook: null_mut(),
        };
        let mut fallback = Vec::new();
        for (index, chord) in chords.iter().enumerate() {
            if unsafe {
                RegisterHotKey(
                    target,
                    index as i32 + 1,
                    chord.modifiers | MOD_NOREPEAT,
                    chord.key,
                )
            } != 0
            {
                keyboard.registered.push(index as i32 + 1);
            } else {
                eprintln!(
                    "Shortcut {} uses the keyboard-hook fallback",
                    bindings[index].keys
                );
                fallback.push((*chord, index));
            }
        }
        let state = HOOK.get_or_init(|| {
            Mutex::new(HookState {
                target: 0,
                fallback: Vec::new(),
                consumed: [false; 256],
            })
        });
        *state
            .lock()
            .map_err(|_| anyhow::anyhow!("keyboard state poisoned"))? = HookState {
            target: target as usize,
            fallback,
            consumed: [false; 256],
        };
        if !state
            .lock()
            .map_err(|_| anyhow::anyhow!("keyboard state poisoned"))?
            .fallback
            .is_empty()
        {
            keyboard.hook = unsafe {
                SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(keyboard_proc),
                    GetModuleHandleW(std::ptr::null()),
                    0,
                )
            };
            if keyboard.hook.is_null() {
                bail!(last_error("install keyboard hook"));
            }
        }
        Ok(keyboard)
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        unsafe {
            if !self.hook.is_null() {
                UnhookWindowsHookEx(self.hook);
            }
            for id in &self.registered {
                UnregisterHotKey(self.target, *id);
            }
        }
        if let Some(state) = HOOK.get().and_then(|s| s.lock().ok()) {
            let mut state = state;
            state.target = 0;
            state.fallback.clear();
        }
    }
}
