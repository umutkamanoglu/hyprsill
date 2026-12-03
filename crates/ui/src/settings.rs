use anyhow::{Context, Result, bail, ensure};
use hyprsill_core::{Config, EXAMPLE_CONFIG};
use hyprsill_windows::{WM_SETTINGS, last_error, wide};
use std::{
    fs,
    path::PathBuf,
    ptr::{null, null_mut},
};
use toml::Value;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const NAV: usize = 10;
const APPLY: usize = 100;
const SAVE: usize = 101;
const CANCEL: usize = 102;
const RESET: usize = 103;
const ADD: usize = 400;
const EDIT: usize = 401;
const REMOVE: usize = 402;
const UP: usize = 403;
const DOWN: usize = 404;
const ENTRY_SAVE: usize = 500;
const ENTRY_CANCEL: usize = 501;
const RESIZE: usize = 9000;
const SCROLL_UP: usize = 9001;
const SCROLL_DOWN: usize = 9002;
const SCROLL_TO: usize = 9003;
const SS_LEFT: u32 = 0;

const PAGES: &[(&str, &str, &str)] = &[
    (
        "theme",
        "Tema",
        "Duvar kâğıdından renk üretin veya kişisel renklerinizi sabitleyin.",
    ),
    (
        "motion",
        "Hareket profilleri",
        "Paneller, odak, çalışma alanı ve pencereler için ayrı süreler.",
    ),
    (
        "input",
        "Fare ve odak",
        "Win+sol sürükleme, Win+sağ boyutlandırma ve isteğe bağlı fare odağı.",
    ),
    (
        "dwindle",
        "Dwindle",
        "Dinamik bölme yönü ve imleç konumuna göre yeni pencere yerleşimi.",
    ),
    (
        "general",
        "Yerleşim",
        "Yerleşim türü, çalışma alanları ve pencere boşlukları.",
    ),
    (
        "appearance",
        "Görünüm",
        "Renkler, pencere kenarlıkları, gölgeler ve saydamlık.",
    ),
    (
        "animation",
        "Hareket",
        "Animasyonu kapatabilir, süreyi ve kare hızı hedefini değiştirebilirsiniz.",
    ),
    (
        "bar",
        "Üst bar",
        "Bar görünürlüğü, yüksekliği ve yazı tipi.",
    ),
    (
        "bindings",
        "Kısayollar",
        "Win+Ctrl+S ayarları açar. En az bir çıkış kısayolu korunmalıdır.",
    ),
    (
        "rules",
        "Pencere kuralları",
        "Seçiciler birlikte eşleşir. Son eşleşen kuralın değeri kazanır.",
    ),
    (
        "workspaces",
        "Monitörler ve alanlar",
        "Monitör ve çalışma alanı için yerleşimi ayrı seçin.",
    ),
    (
        "wallpaper",
        "Duvar kâğıdı",
        "Kendi masaüstü yüzeyini açar. Video desteği Windows codec'lerine bağlıdır.",
    ),
    (
        "wallpaper.monitors",
        "Monitör arka planları",
        "Varsayılan duvar kâğıdını belirli monitörler için değiştirin.",
    ),
];

#[derive(Clone, Copy)]
enum Kind {
    Text,
    Number,
    Float,
    Bool,
    Choice(&'static [&'static str]),
    OptionalBool,
    Lines,
    File,
    Color,
    Curve,
}
#[derive(Clone, Copy)]
struct Spec {
    key: &'static str,
    label: &'static str,
    kind: Kind,
    optional: bool,
}
fn field(key: &'static str, label: &'static str, kind: Kind) -> Spec {
    Spec {
        key,
        label,
        kind,
        optional: false,
    }
}
fn optional(key: &'static str, label: &'static str, kind: Kind) -> Spec {
    Spec {
        key,
        label,
        kind,
        optional: true,
    }
}

fn specs(page: &str) -> Vec<Spec> {
    use Kind::*;
    let layout = Choice(&["dwindle", "master-stack"]);
    match page {
        "theme" => vec![
            field("mode", "Renk kaynağı", Choice(&["wallpaper", "manual"])),
            field("accent", "Yedek vurgu rengi", Color),
            field("source_monitor", "Renk kaynağı monitör (boş: ilk)", Text),
            field("radius", "Yüzey köşeleri (0–32)", Number),
            field("panel_opacity", "Panel opaklığı (0.6–1)", Float),
        ],
        "motion" => vec![
            field("panel_ms", "Panel süresi (ms)", Number),
            field("focus_ms", "Odak süresi (ms)", Number),
            field("workspace_ms", "Çalışma alanı süresi (ms)", Number),
            field("window_ms", "Pencere süresi (ms)", Number),
            field("reduced_motion", "Hareketi azalt", Bool),
            field("curve", "Bezier (x1, y1, x2, y2)", Curve),
        ],
        "input" => vec![
            field("mouse_bindings", "Win+fare etkileşimleri", Bool),
            field("follow_mouse", "Fareyi izleyerek odakla", Bool),
            field("focus_delay_ms", "Odak gecikmesi (0–1000 ms)", Number),
        ],
        "dwindle" => vec![
            field("preserve_split", "Bölme yönlerini koru", Bool),
            field("smart_split", "İmlece göre akıllı bölme", Bool),
        ],
        "general" => vec![
            field("layout", "Yerleşim", layout),
            field("workspace_count", "Alan sayısı (1–32)", Number),
            field("gap_inner", "İç boşluk (0–128)", Number),
            field("gap_outer", "Dış boşluk (0–128)", Number),
        ],
        "appearance" => vec![
            field("active_color", "Aktif kenarlık", Color),
            field("inactive_color", "Pasif kenarlık", Color),
            field("background", "Bar arka planı", Color),
            field("foreground", "Yazı rengi", Color),
            field("border_width", "Kenarlık (0–16)", Number),
            field("shadow_size", "Gölge (0–32)", Number),
            field("blur", "Destek varsa blur", Bool),
        ],
        "animation" => vec![
            field("enabled", "Animasyonları etkinleştir", Bool),
            field("duration_ms", "Süre (0–2000 ms)", Number),
            field("fps", "Kare hızı hedefi (15–240)", Number),
        ],
        "bar" => vec![
            field("floating", "Floating bar", Bool),
            field("margin", "Dış kenar boşluğu (0–64)", Number),
            field("enabled", "Üst barı göster", Bool),
            field("height", "Yükseklik (16–96)", Number),
            field("font", "Yazı tipi", Text),
            field("font_size", "Yazı boyutu (6–32)", Float),
        ],
        "bindings" => vec![
            field("keys", "Tuşlar (Win+Ctrl+S)", Text),
            field(
                "command",
                "İşlem",
                Choice(&[
                    "focus",
                    "move",
                    "resize",
                    "workspace",
                    "send-workspace",
                    "layout",
                    "launch",
                    "toggle-floating",
                    "toggle-fullscreen",
                    "close",
                    "reload",
                    "settings",
                    "launcher",
                    "controls",
                    "overview",
                    "toggle-special",
                    "send-special",
                    "quit",
                ]),
            ),
            field("argument", "Değer / uygulama ve argümanlar", Lines),
        ],
        "rules" => vec![
            optional("class", "Pencere sınıfı", Text),
            optional("process", "Uygulama (ör. notepad.exe)", Text),
            optional("title_contains", "Başlıkta geçen metin", Text),
            optional("floating", "Floating (boş: koru)", OptionalBool),
            optional("workspace", "Çalışma alanı (boş: koru)", Number),
            optional("monitor", "Monitör (boş: koru)", Text),
        ],
        "workspaces" => vec![
            field("monitor", "Monitör aygıt adı", Text),
            field("index", "Çalışma alanı", Number),
            field("layout", "Yerleşim", layout),
        ],
        "wallpaper" => {
            let mut fields = vec![field("enabled", "Duvar kâğıdını etkinleştir", Bool)];
            fields.extend(source_specs());
            fields.extend([
                field("interval_seconds", "Slayt süresi (5–86400 sn)", Number),
                field("muted", "Videoyu sessize al", Bool),
                field("paused", "Videoyu duraklat", Bool),
                field("volume", "Ses seviyesi (0–100)", Number),
                field("pause_on_fullscreen", "Fullscreen sırasında duraklat", Bool),
                field("pause_on_battery", "Pilde video duraklat", Bool),
            ]);
            fields
        }
        "wallpaper.monitors" => {
            let mut fields = vec![field("monitor", "Monitör aygıt adı", Text)];
            fields.extend(source_specs());
            fields
        }
        _ => Vec::new(),
    }
}
fn source_specs() -> Vec<Spec> {
    vec![
        field(
            "mode",
            "İçerik",
            Kind::Choice(&["color", "image", "slideshow", "video"]),
        ),
        field("path", "Resim / video dosyası", Kind::File),
        field("images", "Slayt listesi (satır başına dosya)", Kind::Lines),
        field(
            "fit",
            "Yerleşim",
            Kind::Choice(&["fill", "fit", "stretch", "center"]),
        ),
        field("color", "Zemin rengi", Kind::Color),
    ]
}
fn table<'a>(value: &'a Value, path: &str) -> &'a Value {
    path.split('.')
        .fold(value, |v, key| v.get(key).unwrap_or(&EMPTY))
}
static EMPTY: Value = Value::String(String::new());
fn table_mut<'a>(value: &'a mut Value, path: &str) -> &'a mut Value {
    let mut current = value;
    for key in path.split('.') {
        current = current
            .as_table_mut()
            .unwrap()
            .entry(key.to_owned())
            .or_insert_with(|| Value::Array(Vec::new()));
    }
    current
}
fn list_page(page: &str) -> bool {
    matches!(
        page,
        "bindings" | "rules" | "workspaces" | "wallpaper.monitors"
    )
}

unsafe extern "system" fn proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if let Some(result) = crate::style::message(hwnd, message, w, l) {
        return result;
    }
    let target = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as HWND;
    let post = |id: usize| {
        if !target.is_null() {
            unsafe {
                PostMessageW(target, WM_SETTINGS, hwnd as usize, id as isize);
            }
        }
    };
    match message {
        WM_COMMAND => {
            post(w);
            0
        }
        WM_CLOSE => {
            post(CANCEL);
            0
        }
        WM_SIZE => {
            // Moving the child form during layout must not queue another root
            // layout and form an endless resize-message loop.
            if unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_CHILD } == 0 {
                post(RESIZE);
            }
            0
        }
        WM_MOUSEWHEEL => {
            post(if ((w >> 16) as i16) > 0 {
                SCROLL_UP
            } else {
                SCROLL_DOWN
            });
            0
        }
        WM_VSCROLL => {
            let code = w as u16 as i32;
            if matches!(code, SB_THUMBTRACK | SB_THUMBPOSITION) {
                post(SCROLL_TO | (((w >> 16) & 0xffff) << 16));
                return 0;
            }
            if code == SB_TOP {
                post(SCROLL_TO);
                return 0;
            }
            if code == SB_BOTTOM {
                post(SCROLL_TO | (0xffff << 16));
                return 0;
            }
            post(
                if matches!(w as u16 as i32, SB_LINEUP | SB_PAGEUP | SB_TOP) {
                    SCROLL_UP
                } else {
                    SCROLL_DOWN
                },
            );
            0
        }
        WM_DPICHANGED => {
            unsafe {
                let r = &*(l as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            post(RESIZE);
            0
        }
        WM_ERASEBKGND => {
            let mut r = RECT::default();
            unsafe {
                GetClientRect(hwnd, &mut r);
                FillRect(w as HDC, &r, GetSysColorBrush(COLOR_WINDOW));
            }
            1
        }
        WM_CTLCOLORSTATIC => unsafe {
            SetBkMode(w as HDC, TRANSPARENT as i32);
            SetTextColor(w as HDC, GetSysColor(COLOR_WINDOWTEXT));
            GetSysColorBrush(COLOR_WINDOW) as isize
        },
        WM_GETMINMAXINFO => {
            unsafe {
                let info = &mut *(l as *mut MINMAXINFO);
                info.ptMinTrackSize = POINT { x: 850, y: 600 };
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
}

fn register() -> Result<()> {
    unsafe {
        let class = wide("Hyprsill.Settings.v1");
        let instance = GetModuleHandleW(null());
        let mut existing = WNDCLASSW::default();
        if GetClassInfoW(instance, class.as_ptr(), &mut existing) != 0 {
            return Ok(());
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        ensure!(RegisterClassW(&class) != 0, "register settings window");
    }
    Ok(())
}
fn control(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    id: usize,
    font: HFONT,
) -> Result<HWND> {
    let style = if class == "BUTTON" && style & 0xf == BS_PUSHBUTTON as u32 {
        (style & !0xf) | BS_OWNERDRAW as u32
    } else if class == "LISTBOX" {
        style | LBS_OWNERDRAWFIXED as u32 | LBS_HASSTRINGS as u32
    } else if class == "COMBOBOX" && style & 3 == CBS_DROPDOWNLIST as u32 {
        style | CBS_OWNERDRAWFIXED as u32 | CBS_HASSTRINGS as u32
    } else {
        style
    };
    let hwnd = unsafe {
        CreateWindowExW(
            if class == "Hyprsill.Settings.v1" {
                WS_EX_CONTROLPARENT
            } else if class == "EDIT" || class == "LISTBOX" {
                WS_EX_CLIENTEDGE
            } else {
                0
            },
            wide(class).as_ptr(),
            wide(text).as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            0,
            0,
            1,
            1,
            parent,
            id as HMENU,
            GetModuleHandleW(null()),
            null(),
        )
    };
    if hwnd.is_null() {
        return Err(last_error("create settings control"));
    }
    unsafe {
        SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
    }
    Ok(hwnd)
}
fn read(hwnd: HWND) -> String {
    let length = unsafe { GetWindowTextLengthW(hwnd) }.max(0) as usize;
    let mut text = vec![0u16; length + 1];
    let count =
        unsafe { GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32) }.max(0) as usize;
    String::from_utf16_lossy(&text[..count])
}
fn set_text(hwnd: HWND, value: &str) {
    unsafe {
        SetWindowTextW(hwnd, wide(value).as_ptr());
    }
}
fn bounds(hwnd: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    unsafe {
        GetClientRect(hwnd, &mut r);
    }
    (r.right, r.bottom)
}

struct ConstructionGuard {
    hwnd: HWND,
    fonts: Vec<HFONT>,
    armed: bool,
}
impl Drop for ConstructionGuard {
    fn drop(&mut self) {
        if self.armed {
            unsafe {
                DestroyWindow(self.hwnd);
                for font in &self.fonts {
                    DeleteObject(*font);
                }
            }
        }
    }
}

struct Widget {
    spec: Spec,
    label: HWND,
    input: HWND,
    browse: Option<HWND>,
    y: i32,
    height: i32,
}
struct Form {
    panel: HWND,
    widgets: Vec<Widget>,
    scroll: i32,
    total: i32,
}
impl Form {
    fn new(
        parent: HWND,
        target: HWND,
        font: HFONT,
        fields: Vec<Spec>,
        value: &Value,
        monitor_names: &str,
    ) -> Result<Self> {
        let panel = control(
            parent,
            "Hyprsill.Settings.v1",
            "",
            WS_VSCROLL | WS_CLIPCHILDREN,
            20,
            font,
        )?;
        unsafe {
            SetWindowLongPtrW(panel, GWLP_USERDATA, target as isize);
        }
        let mut form = Self {
            panel,
            widgets: Vec::new(),
            scroll: 0,
            total: 0,
        };
        for (i, spec) in fields.into_iter().enumerate() {
            let v = value.get(spec.key);
            let value = match v {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Array(a)) if matches!(spec.kind, Kind::Curve) => a
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
                Some(Value::Array(a)) => a
                    .iter()
                    .map(|v| v.as_str().unwrap_or(""))
                    .collect::<Vec<_>>()
                    .join("\r\n"),
                Some(value) => value.to_string(),
                None => String::new(),
            };
            let label = control(panel, "STATIC", spec.label, SS_LEFT, 0, font)?;
            let (class, style) = match spec.kind {
                Kind::Bool => ("BUTTON", BS_AUTOCHECKBOX as u32 | WS_TABSTOP),
                Kind::Choice(_) | Kind::OptionalBool => (
                    "COMBOBOX",
                    CBS_DROPDOWNLIST as u32 | WS_TABSTOP | WS_VSCROLL,
                ),
                Kind::Lines => (
                    "EDIT",
                    ES_MULTILINE as u32
                        | ES_AUTOVSCROLL as u32
                        | ES_WANTRETURN as u32
                        | WS_VSCROLL
                        | WS_TABSTOP,
                ),
                Kind::Text if spec.key == "monitor" => (
                    "COMBOBOX",
                    CBS_DROPDOWN as u32 | CBS_AUTOHSCROLL as u32 | WS_TABSTOP | WS_VSCROLL,
                ),
                _ => ("EDIT", ES_AUTOHSCROLL as u32 | WS_TABSTOP),
            };
            let input = control(
                panel,
                class,
                if matches!(spec.kind, Kind::Choice(_) | Kind::OptionalBool | Kind::Bool) {
                    ""
                } else {
                    &value
                },
                style,
                2000 + i,
                font,
            )?;
            unsafe {
                if spec.key == "monitor" {
                    for name in monitor_names.split(", ").filter(|s| !s.is_empty()) {
                        SendMessageW(input, CB_ADDSTRING, 0, wide(name).as_ptr() as isize);
                    }
                    set_text(input, &value);
                }
                match spec.kind {
                    Kind::Bool => {
                        SendMessageW(
                            input,
                            BM_SETCHECK,
                            usize::from(v.and_then(Value::as_bool).unwrap_or(false)),
                            0,
                        );
                    }
                    Kind::Choice(choices) => {
                        for choice in choices {
                            SendMessageW(input, CB_ADDSTRING, 0, wide(choice).as_ptr() as isize);
                        }
                        let index = choices.iter().position(|c| *c == value).unwrap_or(0);
                        SendMessageW(input, CB_SETCURSEL, index, 0);
                    }
                    Kind::OptionalBool => {
                        for choice in ["Koru", "true", "false"] {
                            SendMessageW(input, CB_ADDSTRING, 0, wide(choice).as_ptr() as isize);
                        }
                        SendMessageW(
                            input,
                            CB_SETCURSEL,
                            if value == "true" {
                                1
                            } else if value == "false" {
                                2
                            } else {
                                0
                            },
                            0,
                        );
                    }
                    _ => {
                        SendMessageW(input, EM_SETLIMITTEXT, 1024 * 1024, 0);
                    }
                }
            }
            let browse = if matches!(spec.kind, Kind::File | Kind::Color) || spec.key == "images" {
                Some(control(
                    panel,
                    "BUTTON",
                    if matches!(spec.kind, Kind::Color) {
                        "Renk…"
                    } else {
                        "Dosya…"
                    },
                    WS_TABSTOP | BS_PUSHBUTTON as u32,
                    1000 + i,
                    font,
                )?)
            } else {
                None
            };
            let height = if matches!(spec.kind, Kind::Lines) {
                86
            } else {
                30
            };
            form.widgets.push(Widget {
                spec,
                label,
                input,
                browse,
                y: form.total,
                height,
            });
            form.total += height + 14;
        }
        Ok(form)
    }

    fn layout(&mut self, width: i32, height: i32, scale: f32) {
        let s = |n: i32| (n as f32 * scale).round() as i32;
        let max = (s(self.total) - height).max(0);
        self.scroll = self.scroll.clamp(0, max);
        unsafe {
            SetScrollRange(self.panel, SB_VERT, 0, max, 1);
            SetScrollPos(self.panel, SB_VERT, self.scroll, 1);
        }
        for widget in &self.widgets {
            let y = s(widget.y) - self.scroll;
            let input_x = s(215);
            let aux = if widget.browse.is_some() { s(82) } else { 0 };
            unsafe {
                MoveWindow(widget.label, s(4), y + s(5), s(200), s(42), 1);
                MoveWindow(
                    widget.input,
                    input_x,
                    y,
                    (width - input_x - aux - s(26)).max(30),
                    if matches!(widget.spec.kind, Kind::Choice(_) | Kind::OptionalBool)
                        || widget.spec.key == "monitor"
                    {
                        s(260)
                    } else {
                        s(widget.height)
                    },
                    1,
                );
                if let Some(browse) = widget.browse {
                    MoveWindow(browse, width - s(100), y, s(76), s(30), 1);
                }
            }
        }
    }

    fn collect(&self, value: &mut Value, binding: bool) -> Result<()> {
        let table = value
            .as_table_mut()
            .context("settings section must be a table")?;
        for widget in &self.widgets {
            let text = read(widget.input);
            let text = text.trim();
            if binding && widget.spec.key == "argument" {
                continue;
            }
            let parsed = match widget.spec.kind {
                Kind::Curve => Some(Value::Array(
                    text.trim_matches(['[', ']'])
                        .split([',', ' ', '\r', '\n'])
                        .filter(|s| !s.is_empty())
                        .map(|s| {
                            s.parse::<f64>()
                                .map(Value::Float)
                                .context("Dört Bezier değeri girin")
                        })
                        .collect::<Result<Vec<_>>>()?,
                )),
                Kind::Bool => Some(Value::Boolean(
                    unsafe { SendMessageW(widget.input, BM_GETCHECK, 0, 0) }
                        == BST_CHECKED as isize,
                )),
                Kind::OptionalBool => {
                    match unsafe { SendMessageW(widget.input, CB_GETCURSEL, 0, 0) } {
                        1 => Some(Value::Boolean(true)),
                        2 => Some(Value::Boolean(false)),
                        _ => None,
                    }
                }
                _ if text.is_empty() && widget.spec.optional => None,
                Kind::Number => {
                    Some(Value::Integer(text.parse().with_context(|| {
                        format!("{}: tam sayı girin", widget.spec.label)
                    })?))
                }
                Kind::Float => {
                    Some(Value::Float(text.parse().with_context(|| {
                        format!("{}: sayı girin", widget.spec.label)
                    })?))
                }
                Kind::Lines => Some(Value::Array(
                    text.lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| Value::String(s.into()))
                        .collect(),
                )),
                _ => Some(Value::String(text.into())),
            };
            if let Some(parsed) = parsed {
                table.insert(widget.spec.key.into(), parsed);
            } else {
                table.remove(widget.spec.key);
            }
        }
        if binding {
            let command = table.get("command").and_then(Value::as_str).unwrap_or("");
            let text = self
                .widgets
                .iter()
                .find(|w| w.spec.key == "argument")
                .map(|w| read(w.input))
                .unwrap_or_default();
            let argument = match command {
                "launch" => Some(Value::Array(
                    text.lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| Value::String(s.into()))
                        .collect(),
                )),
                "workspace" | "send-workspace" => Some(Value::Integer(
                    text.trim()
                        .parse()
                        .context("Çalışma alanı için sayı girin")?,
                )),
                "focus" | "move" | "resize" | "layout" => Some(Value::String(text.trim().into())),
                _ => None,
            };
            if let Some(argument) = argument {
                table.insert("argument".into(), argument);
            } else {
                table.remove("argument");
            }
        }
        Ok(())
    }

    fn browse(&self, index: usize, owner: HWND) {
        if let Some(widget) = self.widgets.get(index) {
            crate::dialogs::open(
                owner,
                widget.input,
                matches!(widget.spec.kind, Kind::Color),
                widget.spec.key == "images",
                read(widget.input),
            );
        }
    }
}
impl Drop for Form {
    fn drop(&mut self) {
        if !self.panel.is_null() {
            unsafe {
                DestroyWindow(self.panel);
            }
        }
    }
}

struct Editor {
    hwnd: HWND,
    form: Form,
    value: Value,
    index: Option<usize>,
}
impl Drop for Editor {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.form.panel);
            self.form.panel = null_mut();
            DestroyWindow(self.hwnd);
        }
    }
}

pub enum SettingsRequest {
    Apply(Config),
    Save(Config),
    Close(Option<Config>),
}

pub struct SettingsWindow {
    pub hwnd: HWND,
    target: HWND,
    nav: HWND,
    title: HWND,
    description: HWND,
    status: HWND,
    buttons: Vec<HWND>,
    list: Option<HWND>,
    list_buttons: Vec<HWND>,
    form: Option<Form>,
    editor: Option<Editor>,
    font: HFONT,
    heading_font: HFONT,
    page: usize,
    draft: Value,
    baseline: Config,
    pub expected_bytes: Vec<u8>,
    pub path: PathBuf,
    previewed: bool,
    monitor_names: String,
}

impl SettingsWindow {
    pub fn invalidate_theme(&self) {
        crate::style::invalidate(self.hwnd);
    }
    pub fn new(
        target: HWND,
        config: &Config,
        path: PathBuf,
        monitors: &[hyprsill_core::Monitor],
    ) -> Result<Self> {
        register()?;
        let location = monitors.first().context("no monitor for settings")?;
        let dpi = location.dpi;
        let s = |n: i32| (n as i64 * dpi as i64 / 96) as i32;
        unsafe {
            let font = CreateFontW(
                -s(14),
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                DEFAULT_PITCH as u32,
                wide("Segoe UI").as_ptr(),
            );
            let heading_font = CreateFontW(
                -s(24),
                0,
                0,
                0,
                FW_SEMIBOLD as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                DEFAULT_PITCH as u32,
                wide("Segoe UI").as_ptr(),
            );
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                wide("Hyprsill.Settings.v1").as_ptr(),
                wide("Hyprsill — Ayarlar").as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                location.work.x + s(30),
                location.work.y + s(30),
                s(1050).min(location.work.width),
                s(780).min(location.work.height),
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if hwnd.is_null() {
                DeleteObject(font);
                DeleteObject(heading_font);
                return Err(last_error("create settings window"));
            }
            let mut guard = ConstructionGuard {
                hwnd,
                fonts: vec![font, heading_font],
                armed: true,
            };
            ensure!(
                !font.is_null() && !heading_font.is_null(),
                "create settings fonts"
            );
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, target as isize);
            crate::style::dark_title(hwnd);
            let nav = control(
                hwnd,
                "LISTBOX",
                "",
                LBS_NOTIFY as u32 | WS_TABSTOP | WS_VSCROLL,
                NAV,
                font,
            )?;
            for (_, label, _) in PAGES {
                SendMessageW(nav, LB_ADDSTRING, 0, wide(label).as_ptr() as isize);
            }
            SendMessageW(nav, LB_SETCURSEL, 0, 0);
            let title = control(hwnd, "STATIC", "", SS_LEFT, 0, heading_font)?;
            let description = control(hwnd, "STATIC", "", SS_LEFT, 0, font)?;
            let status = control(
                hwnd,
                "STATIC",
                "Değişiklikleri önce Uygula ile deneyebilir, Kaydet ile kalıcılaştırabilirsiniz.",
                SS_LEFT,
                0,
                font,
            )?;
            let mut buttons = Vec::new();
            for (id, label) in [
                (RESET, "Varsayılanlar"),
                (APPLY, "Uygula"),
                (SAVE, "Kaydet"),
                (CANCEL, "İptal"),
            ] {
                buttons.push(control(
                    hwnd,
                    "BUTTON",
                    label,
                    BS_PUSHBUTTON as u32 | WS_TABSTOP,
                    id,
                    font,
                )?);
            }
            let draft = Value::try_from(config)?;
            let mut window = Self {
                hwnd,
                target,
                nav,
                title,
                description,
                status,
                buttons,
                list: None,
                list_buttons: Vec::new(),
                form: None,
                editor: None,
                font,
                heading_font,
                page: 0,
                draft,
                baseline: config.clone(),
                expected_bytes: fs::read(&path)?,
                path,
                previewed: false,
                monitor_names: monitors
                    .iter()
                    .map(|m| m.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            guard.armed = false;
            window.show_page()?;
            ShowWindow(hwnd, SW_SHOWNORMAL);
            SetForegroundWindow(hwnd);
            Ok(window)
        }
    }

    pub fn show(&self) {
        unsafe {
            ShowWindow(self.hwnd, SW_RESTORE);
            if let Some(editor) = &self.editor {
                ShowWindow(editor.hwnd, SW_RESTORE);
                SetForegroundWindow(editor.hwnd);
            } else {
                SetForegroundWindow(self.hwnd);
            }
        }
    }
    pub fn is_dialog_message(&self, message: &MSG) -> bool {
        unsafe {
            if let Some(editor) = &self.editor {
                if IsDialogMessageW(editor.hwnd, message) != 0 {
                    return true;
                }
            }
            IsDialogMessageW(self.hwnd, message) != 0
        }
    }
    pub fn report(&self, message: &str) {
        set_text(self.status, message);
    }
    pub fn report_error(&self, message: &str) {
        self.report(message);
        let owner = self
            .editor
            .as_ref()
            .map(|editor| editor.hwnd)
            .unwrap_or(self.hwnd);
        unsafe {
            MessageBoxW(
                owner,
                wide(message).as_ptr(),
                wide("Ayarı kontrol edin").as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    pub fn accepted(&mut self, config: &Config, saved: Option<Vec<u8>>) -> Result<()> {
        self.draft = Value::try_from(config)?;
        if let Some(bytes) = saved {
            self.expected_bytes = bytes;
            self.baseline = config.clone();
            self.previewed = false;
            self.report("Kaydedildi. Önceki ayar dosyası .toml.bak olarak saklandı.");
        } else {
            self.previewed = true;
            self.report("Uygulandı. Kaydet kalıcılaştırır; İptal önceki ayarlara döner.");
        }
        Ok(())
    }

    fn collect(&mut self) -> Result<()> {
        if let Some(form) = &self.form {
            form.collect(table_mut(&mut self.draft, PAGES[self.page].0), false)?;
        }
        Ok(())
    }
    fn list(&self) -> Vec<Value> {
        table(&self.draft, PAGES[self.page].0)
            .as_array()
            .cloned()
            .unwrap_or_default()
    }
    fn selected(&self) -> Option<usize> {
        self.list.and_then(|list| {
            let index = unsafe { SendMessageW(list, LB_GETCURSEL, 0, 0) };
            (index >= 0).then_some(index as usize)
        })
    }

    fn show_page(&mut self) -> Result<()> {
        self.form.take();
        if let Some(list) = self.list.take() {
            unsafe {
                DestroyWindow(list);
            }
        }
        for button in self.list_buttons.drain(..) {
            unsafe {
                DestroyWindow(button);
            }
        }
        let (page, title, description) = PAGES[self.page];
        set_text(self.title, title);
        set_text(
            self.description,
            &format!("{description}\r\nMonitörler: {}", self.monitor_names),
        );
        if list_page(page) {
            let list = control(
                self.hwnd,
                "LISTBOX",
                "",
                WS_VSCROLL | WS_TABSTOP | LBS_NOTIFY as u32 | LBS_NOINTEGRALHEIGHT as u32,
                30,
                self.font,
            )?;
            for (i, value) in self.list().iter().enumerate() {
                let text = match page {
                    "bindings" => format!(
                        "{}    →    {} {}",
                        value.get("keys").and_then(Value::as_str).unwrap_or(""),
                        value.get("command").and_then(Value::as_str).unwrap_or(""),
                        value
                            .get("argument")
                            .map(ToString::to_string)
                            .unwrap_or_default()
                    ),
                    "workspaces" => format!(
                        "{}    Alan {}    {}",
                        value.get("monitor").and_then(Value::as_str).unwrap_or(""),
                        value
                            .get("index")
                            .map(ToString::to_string)
                            .unwrap_or_default(),
                        value.get("layout").and_then(Value::as_str).unwrap_or("")
                    ),
                    "wallpaper.monitors" => format!(
                        "{}    {}",
                        value.get("monitor").and_then(Value::as_str).unwrap_or(""),
                        value.get("mode").and_then(Value::as_str).unwrap_or("color")
                    ),
                    _ => format!(
                        "{}. {}",
                        i + 1,
                        value
                            .as_table()
                            .map(|t| t
                                .iter()
                                .map(|(k, v)| format!("{k}: {v}"))
                                .collect::<Vec<_>>()
                                .join("    "))
                            .unwrap_or_default()
                    ),
                };
                unsafe {
                    SendMessageW(list, LB_ADDSTRING, 0, wide(&text).as_ptr() as isize);
                }
            }
            self.list = Some(list);
            for (id, label) in [
                (ADD, "Ekle"),
                (EDIT, "Düzenle"),
                (REMOVE, "Sil"),
                (UP, "Yukarı"),
                (DOWN, "Aşağı"),
            ] {
                self.list_buttons.push(control(
                    self.hwnd,
                    "BUTTON",
                    label,
                    WS_TABSTOP | BS_PUSHBUTTON as u32,
                    id,
                    self.font,
                )?);
            }
        } else {
            self.form = Some(Form::new(
                self.hwnd,
                self.target,
                self.font,
                specs(page),
                table(&self.draft, page),
                &self.monitor_names,
            )?);
        }
        self.layout();
        Ok(())
    }

    fn layout(&mut self) {
        let (width, height) = bounds(self.hwnd);
        let dpi = hyprsill_windows::window_monitor(hyprsill_windows::window_id(self.hwnd))
            .and_then(|name| {
                hyprsill_windows::monitors()
                    .into_iter()
                    .find(|m| m.name == name)
            })
            .map(|m| m.dpi)
            .unwrap_or(96);
        let scale = dpi as f32 / 96.0;
        let s = |n: i32| (n as f32 * scale).round() as i32;
        let x = s(215);
        let content_width = (width - x - s(20)).max(s(300));
        let content_height = (height - s(180)).max(s(200));
        unsafe {
            MoveWindow(self.nav, s(18), s(20), s(175), height - s(40), 1);
            MoveWindow(self.title, x, s(18), content_width, s(34), 1);
            MoveWindow(self.description, x, s(58), content_width, s(48), 1);
            MoveWindow(self.status, x, height - s(75), content_width, s(35), 1);
            for (i, button) in self.buttons.iter().enumerate() {
                MoveWindow(
                    *button,
                    if i == 0 {
                        x
                    } else {
                        width - s(110 * (4 - i) as i32)
                    },
                    height - s(36),
                    s(100),
                    s(28),
                    1,
                );
            }
            if let Some(form) = &mut self.form {
                MoveWindow(form.panel, x, s(112), content_width, content_height, 1);
                form.layout(content_width, content_height, scale);
            }
            if let Some(list) = self.list {
                MoveWindow(list, x, s(112), content_width, content_height - s(40), 1);
            }
            for (i, button) in self.list_buttons.iter().enumerate() {
                MoveWindow(
                    *button,
                    x + s(i as i32 * 100),
                    s(112) + content_height - s(32),
                    s(90),
                    s(28),
                    1,
                );
            }
        }
        if let Some(editor) = &mut self.editor {
            let (w, h) = bounds(editor.hwnd);
            unsafe {
                MoveWindow(
                    GetDlgItem(editor.hwnd, 550),
                    s(16),
                    s(12),
                    w - s(32),
                    s(65),
                    1,
                );
                MoveWindow(editor.form.panel, s(16), s(88), w - s(32), h - s(142), 1);
            }
            editor.form.layout(w - s(32), h - s(142), scale);
            unsafe {
                MoveWindow(
                    GetDlgItem(editor.hwnd, ENTRY_SAVE as i32),
                    w - s(220),
                    h - s(42),
                    s(96),
                    s(30),
                    1,
                );
                MoveWindow(
                    GetDlgItem(editor.hwnd, ENTRY_CANCEL as i32),
                    w - s(112),
                    h - s(42),
                    s(96),
                    s(30),
                    1,
                );
            }
        }
    }

    fn open_editor(&mut self, index: Option<usize>) -> Result<()> {
        if self.editor.is_some() {
            return Ok(());
        }
        let page = PAGES[self.page].0;
        let value = index.and_then(|i| self.list().get(i).cloned()).unwrap_or_else(|| match page {
            "bindings" => toml::toml! { keys = "Win+Ctrl+F1" command = "settings" }.into(),
            "rules" => toml::toml! { process = "notepad.exe" floating = true }.into(),
            "workspaces" => toml::toml! { monitor = "\\\\.\\DISPLAY1" index = 1 layout = "dwindle" }.into(),
            _ => toml::toml! { monitor = "\\\\.\\DISPLAY1" mode = "color" path = "" images = [] fit = "fill" color = "#18202a" }.into(),
        });
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_DLGMODALFRAME,
                wide("Hyprsill.Settings.v1").as_ptr(),
                wide("Hyprsill — Kaydı düzenle").as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                850,
                650,
                self.hwnd,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if hwnd.is_null() {
                return Err(last_error("create settings editor"));
            }
            let mut guard = ConstructionGuard {
                hwnd,
                fonts: Vec::new(),
                armed: true,
            };
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, self.target as isize);
            let form = Form::new(
                hwnd,
                self.target,
                self.font,
                specs(page),
                &value,
                &self.monitor_names,
            )?;
            let hint = if page == "bindings" {
                "focus / move / resize: left, right, up, down. workspace: sayı. layout: dwindle veya master-stack. launch: ilk satır uygulama, sonraki satırlar ayrı argümanlar. Diğer işlemlerde değer gerekmez."
            } else {
                "Boş bırakılan isteğe bağlı alanlar mevcut davranışı korur. Monitör aygıt adını listeden seçebilir veya yazabilirsiniz."
            };
            control(hwnd, "STATIC", hint, SS_LEFT, 550, self.font)?;
            control(
                hwnd,
                "BUTTON",
                "Tamam",
                WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
                ENTRY_SAVE,
                self.font,
            )?;
            control(
                hwnd,
                "BUTTON",
                "İptal",
                WS_TABSTOP | BS_PUSHBUTTON as u32,
                ENTRY_CANCEL,
                self.font,
            )?;
            self.editor = Some(Editor {
                hwnd,
                form,
                value,
                index,
            });
            guard.armed = false;
            EnableWindow(self.hwnd, 0);
            self.layout();
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
        }
        Ok(())
    }
    fn close_editor(&mut self) {
        self.editor.take();
        unsafe {
            EnableWindow(self.hwnd, 1);
            SetForegroundWindow(self.hwnd);
        }
    }

    pub fn handle(&mut self, sender: HWND, command: usize) -> Result<Option<SettingsRequest>> {
        let valid_sender = sender == self.hwnd
            || self.form.as_ref().is_some_and(|form| form.panel == sender)
            || self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.hwnd == sender || editor.form.panel == sender);
        if !valid_sender {
            return Ok(None);
        }
        let id = command & 0xffff;
        let notification = (command >> 16) & 0xffff;
        if id == RESIZE {
            self.layout();
            return Ok(None);
        }
        if id == SCROLL_UP || id == SCROLL_DOWN || id == SCROLL_TO {
            let form = if let Some(editor) = &mut self.editor {
                Some(&mut editor.form)
            } else {
                self.form.as_mut()
            };
            if let Some(form) = form {
                if id == SCROLL_TO {
                    form.scroll = notification as i32;
                } else {
                    form.scroll += if id == SCROLL_UP { -90 } else { 90 };
                }
            }
            self.layout();
            return Ok(None);
        }
        if (1000..2000).contains(&id) {
            if let Some(editor) = &self.editor {
                editor.form.browse(id - 1000, editor.hwnd);
            } else if let Some(form) = &self.form {
                form.browse(id - 1000, self.hwnd);
            }
            return Ok(None);
        }
        if self.editor.is_some() {
            match id {
                CANCEL | ENTRY_CANCEL | 2 => self.close_editor(),
                ENTRY_SAVE | 1 => {
                    let editor = self.editor.as_mut().unwrap();
                    editor
                        .form
                        .collect(&mut editor.value, PAGES[self.page].0 == "bindings")?;
                    let mut candidate = self.draft.clone();
                    let array = table_mut(&mut candidate, PAGES[self.page].0)
                        .as_array_mut()
                        .unwrap();
                    if let Some(index) = editor.index {
                        array[index] = editor.value.clone();
                    } else {
                        array.push(editor.value.clone());
                    }
                    validate_entry(PAGES[self.page].0, &editor.value)?;
                    self.draft = candidate;
                    self.close_editor();
                    self.show_page()?;
                }
                _ => {}
            }
            return Ok(None);
        }
        match id {
            NAV if notification == LBN_SELCHANGE as usize => {
                if let Err(error) = self.collect() {
                    unsafe {
                        SendMessageW(self.nav, LB_SETCURSEL, self.page, 0);
                    }
                    return Err(error);
                }
                let index = unsafe { SendMessageW(self.nav, LB_GETCURSEL, 0, 0) };
                if (0..PAGES.len() as isize).contains(&index) {
                    self.page = index as usize;
                    self.show_page()?;
                }
            }
            ADD => self.open_editor(None)?,
            EDIT => {
                if let Some(index) = self.selected() {
                    self.open_editor(Some(index))?;
                }
            }
            30 if notification == LBN_DBLCLK as usize => {
                if let Some(index) = self.selected() {
                    self.open_editor(Some(index))?;
                }
            }
            REMOVE => {
                if let Some(index) = self.selected() {
                    let confirmed = unsafe {
                        MessageBoxW(
                            self.hwnd,
                            wide("Seçili kayıt silinsin mi?").as_ptr(),
                            wide("Hyprsill").as_ptr(),
                            MB_YESNO | MB_ICONQUESTION,
                        )
                    };
                    if confirmed == IDYES {
                        table_mut(&mut self.draft, PAGES[self.page].0)
                            .as_array_mut()
                            .unwrap()
                            .remove(index);
                        self.show_page()?;
                    }
                }
            }
            UP | DOWN => {
                if let Some(index) = self.selected() {
                    let array = table_mut(&mut self.draft, PAGES[self.page].0)
                        .as_array_mut()
                        .unwrap();
                    let next = if id == UP {
                        index.saturating_sub(1)
                    } else {
                        (index + 1).min(array.len().saturating_sub(1))
                    };
                    array.swap(index, next);
                    self.show_page()?;
                    unsafe {
                        SendMessageW(self.list.unwrap(), LB_SETCURSEL, next, 0);
                    }
                }
            }
            APPLY | SAVE | 1 => {
                self.collect()?;
                let config: Config = self.draft.clone().try_into().context("Ayarlar okunamadı")?;
                config.validate()?;
                hyprsill_windows::validate_bindings(&config.bindings)?;
                return Ok(Some(if id == APPLY {
                    SettingsRequest::Apply(config)
                } else {
                    SettingsRequest::Save(config)
                }));
            }
            CANCEL | 2 => {
                // Collect may fail while a numeric edit is incomplete; cancellation must still work.
                let incomplete = self.collect().is_err();
                let changed =
                    incomplete || self.draft != Value::try_from(&self.baseline)? || self.previewed;
                if changed
                    && unsafe {
                        MessageBoxW(self.hwnd, wide("Kaydedilmemiş değişikliklerden vazgeçilsin mi? Uygulanan önizleme geri alınacak.").as_ptr(), wide("Hyprsill").as_ptr(), MB_YESNO | MB_ICONQUESTION)
                    } != IDYES
                {
                    return Ok(None);
                }
                return Ok(Some(SettingsRequest::Close(
                    self.previewed.then(|| self.baseline.clone()),
                )));
            }
            RESET => {
                if unsafe {
                    MessageBoxW(self.hwnd, wide("Tüm ayarlar varsayılan taslağa dönsün mü? Kaydedene kadar dosya değişmez.").as_ptr(), wide("Hyprsill").as_ptr(), MB_YESNO | MB_ICONQUESTION)
                } == IDYES
                {
                    self.draft = Value::try_from(Config::parse(EXAMPLE_CONFIG)?)?;
                    self.show_page()?;
                    self.report("Varsayılanlar taslağa alındı. Uygula veya Kaydet ile devam edin.");
                }
            }
            _ => {
                let _ = sender;
            }
        }
        Ok(None)
    }
}
impl Drop for SettingsWindow {
    fn drop(&mut self) {
        self.editor.take();
        self.form.take();
        unsafe {
            DestroyWindow(self.hwnd);
            DeleteObject(self.font);
            DeleteObject(self.heading_font);
        }
    }
}

fn validate_entry(page: &str, value: &Value) -> Result<()> {
    match page {
        "bindings" => {
            let binding: hyprsill_core::Binding = value.clone().try_into()?;
            hyprsill_windows::validate_bindings(&[binding])?;
        }
        "rules" => {
            let rule: hyprsill_core::WindowRule = value.clone().try_into()?;
            ensure!(
                rule.class.as_ref().is_some_and(|s| !s.trim().is_empty())
                    || rule.process.as_ref().is_some_and(|s| !s.trim().is_empty())
                    || rule
                        .title_contains
                        .as_ref()
                        .is_some_and(|s| !s.trim().is_empty()),
                "En az bir pencere seçicisi girin"
            );
            if let Some(index) = rule.workspace {
                ensure!((1..=32).contains(&index), "Çalışma alanı 1–32 olmalı");
            }
        }
        "workspaces" => {
            let ws: hyprsill_core::WorkspaceConfig = value.clone().try_into()?;
            ensure!(
                !ws.monitor.trim().is_empty() && (1..=32).contains(&ws.index),
                "Monitör adı ve 1–32 arasında alan numarası girin"
            );
        }
        "wallpaper.monitors" => {
            let source: hyprsill_core::MonitorWallpaper = value.clone().try_into()?;
            hyprsill_core::Wallpaper {
                monitors: vec![source],
                ..Default::default()
            }
            .validate()?;
        }
        _ => bail!("Unknown settings entry"),
    }
    Ok(())
}
