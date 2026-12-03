use hyprsill_windows::{WM_DIALOG_RESULT, wide};
use std::{
    ptr::null,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::{
    Foundation::*,
    System::Com::*,
    UI::{Controls::Dialogs::*, WindowsAndMessaging::*},
};
struct Reply {
    input: usize,
    owner: usize,
    cookie: usize,
    value: Option<String>,
}
fn queue() -> &'static Mutex<Vec<Reply>> {
    static Q: OnceLock<Mutex<Vec<Reply>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(Vec::new()))
}
pub fn open(owner: HWND, input: HWND, color: bool, append: bool, original: String) {
    static COOKIE: AtomicUsize = AtomicUsize::new(1);
    let cookie = COOKIE.fetch_add(1, Ordering::Relaxed);
    let owner = owner as usize;
    let input = input as usize;
    unsafe {
        SetPropW(
            input as HWND,
            wide("Hyprsill.DialogCookie").as_ptr(),
            cookie as HANDLE,
        );
        SetPropW(
            owner as HWND,
            wide("Hyprsill.DialogOwner").as_ptr(),
            cookie as HANDLE,
        );
        EnableWindow(owner as HWND, 0);
    }
    let target = unsafe { GetWindowLongPtrW(owner as HWND, GWLP_USERDATA) } as usize;
    std::thread::spawn(move || unsafe {
        let initialized = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) >= 0;
        let value = if !initialized {
            None
        } else if color {
            let rgb = hyprsill_core::parse_color(&original).unwrap_or([0.0; 3]);
            let mut custom = [0u32; 16];
            let mut dialog = CHOOSECOLORW {
                lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
                hwndOwner: owner as HWND,
                rgbResult: (rgb[0] * 255.0) as u32
                    | (((rgb[1] * 255.0) as u32) << 8)
                    | (((rgb[2] * 255.0) as u32) << 16),
                lpCustColors: custom.as_mut_ptr(),
                Flags: CC_FULLOPEN | CC_RGBINIT,
                ..Default::default()
            };
            if ChooseColorW(&mut dialog) != 0 {
                let c = dialog.rgbResult;
                Some(format!(
                    "#{:02x}{:02x}{:02x}",
                    c & 255,
                    (c >> 8) & 255,
                    (c >> 16) & 255
                ))
            } else {
                None
            }
        } else {
            let mut file = vec![0u16; 32768];
            let filter:Vec<_>="Resim veya video\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.mp4;*.wmv;*.avi;*.mov;*.m4v\0Tüm dosyalar\0*.*\0\0".encode_utf16().collect();
            let mut dialog = OPENFILENAMEW {
                lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
                hwndOwner: owner as HWND,
                lpstrFilter: filter.as_ptr(),
                lpstrFile: file.as_mut_ptr(),
                nMaxFile: file.len() as u32,
                Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER,
                ..Default::default()
            };
            if GetOpenFileNameW(&mut dialog) != 0 {
                let path = String::from_utf16_lossy(
                    &file[..file.iter().position(|c| *c == 0).unwrap_or(file.len())],
                );
                Some(if append && !original.is_empty() {
                    format!("{original}\r\n{path}")
                } else {
                    path
                })
            } else {
                None
            }
        };
        if initialized {
            CoUninitialize();
        }
        if let Ok(mut q) = queue().lock() {
            q.push(Reply {
                input,
                owner,
                cookie,
                value,
            });
        }
        PostMessageW(target as HWND, WM_DIALOG_RESULT, 0, 0);
    });
}
pub fn complete() {
    let replies = queue()
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    for reply in replies {
        unsafe {
            if GetPropW(reply.owner as HWND, wide("Hyprsill.DialogOwner").as_ptr()) as usize
                == reply.cookie
            {
                RemovePropW(reply.owner as HWND, wide("Hyprsill.DialogOwner").as_ptr());
                EnableWindow(reply.owner as HWND, 1);
            }
            // A destroyed/rebuilt form must never receive a stale dialog response, even
            // if Windows has already reused its HWND for a different control.
            if GetPropW(reply.input as HWND, wide("Hyprsill.DialogCookie").as_ptr()) as usize
                != reply.cookie
            {
                continue;
            }
            RemovePropW(reply.input as HWND, wide("Hyprsill.DialogCookie").as_ptr());
            if let Some(value) = reply.value {
                SetWindowTextW(reply.input as HWND, wide(&value).as_ptr());
            }
            EnableWindow(reply.owner as HWND, 1);
            SetForegroundWindow(reply.owner as HWND);
        }
    }
}
