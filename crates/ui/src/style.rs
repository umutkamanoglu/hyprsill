use hyprsill_core::{Config, ThemeTokens};
use hyprsill_windows::wide;
use std::{
    ptr::null,
    sync::{Mutex, OnceLock},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
    UI::{Controls::*, WindowsAndMessaging::*},
};

struct Style {
    theme: ThemeTokens,
    background: usize,
    surface: usize,
}
impl Drop for Style {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.background as HGDIOBJ);
            DeleteObject(self.surface as HGDIOBJ);
        }
    }
}
fn rgb(c: [f32; 3]) -> u32 {
    (c[0] * 255.0) as u32 | (((c[1] * 255.0) as u32) << 8) | (((c[2] * 255.0) as u32) << 16)
}
fn make(theme: ThemeTokens) -> Style {
    unsafe {
        Style {
            background: CreateSolidBrush(rgb(theme.background)) as usize,
            surface: CreateSolidBrush(rgb(theme.elevated)) as usize,
            theme,
        }
    }
}
fn state() -> &'static Mutex<Style> {
    static STYLE: OnceLock<Mutex<Style>> = OnceLock::new();
    STYLE.get_or_init(|| Mutex::new(make(ThemeTokens::resolve(&Config::default(), None))))
}
pub fn set(theme: ThemeTokens) {
    if let Ok(mut style) = state().lock() {
        if style.theme != theme {
            *style = make(theme);
        }
    }
}
pub fn dark_title(hwnd: HWND) {
    unsafe {
        let enabled = 1i32;
        DwmSetWindowAttribute(hwnd, 20, &enabled as *const _ as *const _, 4);
    }
}
pub fn message(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    let style = state().lock().ok()?;
    unsafe {
        match message {
            WM_ERASEBKGND => {
                let mut r = RECT::default();
                GetClientRect(hwnd, &mut r);
                FillRect(w as HDC, &r, style.background as HBRUSH);
                Some(1)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                SetBkMode(w as HDC, TRANSPARENT as i32);
                SetTextColor(w as HDC, rgb(style.theme.foreground));
                Some(style.background as isize)
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                SetBkColor(w as HDC, rgb(style.theme.elevated));
                SetTextColor(w as HDC, rgb(style.theme.foreground));
                Some(style.surface as isize)
            }
            WM_MEASUREITEM => {
                let item = &mut *(l as *mut MEASUREITEMSTRUCT);
                item.itemHeight = (32 * hyprsill_windows::window_dpi(hwnd) / 96).max(20);
                Some(1)
            }
            WM_DRAWITEM => {
                let item = &*(l as *const DRAWITEMSTRUCT);
                if !matches!(item.CtlType, ODT_BUTTON | ODT_LISTBOX | ODT_COMBOBOX) {
                    return None;
                }
                let selected = item.itemState & (ODS_SELECTED | ODS_FOCUS) != 0;
                let bg = if selected {
                    style.theme.elevated
                } else {
                    style.theme.surface
                };
                let brush = CreateSolidBrush(rgb(bg));
                let pen = CreatePen(
                    PS_SOLID,
                    1,
                    rgb(if selected {
                        style.theme.accent
                    } else {
                        style.theme.outline
                    }),
                );
                let oldbrush = SelectObject(item.hDC, brush);
                let oldpen = SelectObject(item.hDC, pen);
                RoundRect(
                    item.hDC,
                    item.rcItem.left + 2,
                    item.rcItem.top + 2,
                    item.rcItem.right - 2,
                    item.rcItem.bottom - 2,
                    10,
                    10,
                );
                SelectObject(item.hDC, oldpen);
                SelectObject(item.hDC, oldbrush);
                DeleteObject(brush);
                DeleteObject(pen);
                let mut text = if item.CtlType == ODT_BUTTON {
                    let n = GetWindowTextLengthW(item.hwndItem).max(0) as usize;
                    let mut v = vec![0u16; n + 1];
                    GetWindowTextW(item.hwndItem, v.as_mut_ptr(), v.len() as i32);
                    v
                } else if item.itemID != u32::MAX {
                    let (len, get) = if item.CtlType == ODT_LISTBOX {
                        (LB_GETTEXTLEN, LB_GETTEXT)
                    } else {
                        (CB_GETLBTEXTLEN, CB_GETLBTEXT)
                    };
                    let n = SendMessageW(item.hwndItem, len, item.itemID as usize, 0);
                    if n < 0 || n > 65535 {
                        return Some(1);
                    }
                    let mut v = vec![0u16; n as usize + 1];
                    SendMessageW(
                        item.hwndItem,
                        get,
                        item.itemID as usize,
                        v.as_mut_ptr() as isize,
                    );
                    v
                } else {
                    wide("")
                };
                let font = SendMessageW(item.hwndItem, WM_GETFONT, 0, 0);
                let oldfont = SelectObject(item.hDC, font as HGDIOBJ);
                SetBkMode(item.hDC, TRANSPARENT as i32);
                SetTextColor(
                    item.hDC,
                    rgb(if item.itemState & ODS_DISABLED != 0 {
                        style.theme.secondary
                    } else {
                        style.theme.foreground
                    }),
                );
                let mut r = item.rcItem;
                r.left += 12;
                r.right -= 10;
                DrawTextW(
                    item.hDC,
                    text.as_mut_ptr(),
                    -1,
                    &mut r,
                    DT_SINGLELINE
                        | DT_VCENTER
                        | DT_END_ELLIPSIS
                        | if item.CtlType == ODT_BUTTON {
                            DT_CENTER
                        } else {
                            DT_LEFT
                        },
                );
                SelectObject(item.hDC, oldfont);
                Some(1)
            }
            _ => None,
        }
    }
}
unsafe extern "system" fn repaint(hwnd: HWND, _: LPARAM) -> i32 {
    unsafe {
        InvalidateRect(hwnd, null(), 1);
    }
    1
}
pub fn invalidate(hwnd: HWND) {
    unsafe {
        InvalidateRect(hwnd, null(), 1);
        EnumChildWindows(hwnd, Some(repaint), 0);
    }
}
