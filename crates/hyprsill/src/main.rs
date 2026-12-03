#[cfg(windows)]
mod app;

#[cfg(all(windows, not(target_arch = "x86_64")))]
compile_error!("Hyprsill currently supports only x86_64 Windows targets.");

#[cfg(windows)]
fn start() -> anyhow::Result<()> {
    use anyhow::{Context, bail};
    use hyprsill_core::{Config, EXAMPLE_CONFIG, config_path};
    use hyprsill_windows::{
        ConfigWatcher, ConsoleControl, ControlWindow, EventHooks, Instance, Journal,
    };
    let mut config = None;
    let mut recover_only = false;
    let mut settings_requested = false;
    let mut experimental_capture = false;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--config" {
            config = Some(std::path::PathBuf::from(
                args.next().context("--config requires a path")?,
            ));
        } else if arg == "--recover" {
            recover_only = true;
        } else if arg == "--settings" {
            settings_requested = true;
        } else if arg == "--experimental-capture" {
            experimental_capture = true;
        } else if arg == "--help" || arg == "-h" {
            println!(
                "hyprsill [--config PATH] [--settings | --recover] [--experimental-capture]\n\nRust window manager for Windows 10 1507+ and Windows 11 x64.\nDefault config: %APPDATA%\\hyprsill\\config.toml\n--settings opens settings in the running instance, or starts Hyprsill with settings.\n--experimental-capture enables optional live window previews (Windows capture indicator remains visible).\n--recover restores windows from a previous interrupted session and exits.\nRight-click the bar to open settings. Default exit shortcut: Win+Ctrl+Escape."
            );
            return Ok(());
        } else {
            bail!("unknown argument: {}", arg.to_string_lossy());
        }
    }
    if settings_requested && recover_only {
        bail!("--settings and --recover cannot be combined");
    }
    if settings_requested {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let existing = unsafe {
            FindWindowW(
                hyprsill_windows::wide("Hyprsill.Control.v1").as_ptr(),
                std::ptr::null(),
            )
        };
        if !existing.is_null() {
            let mut owner = 0;
            unsafe {
                GetWindowThreadProcessId(existing, &mut owner);
                AllowSetForegroundWindow(owner);
            }
            if unsafe { PostMessageW(existing, hyprsill_windows::WM_OPEN_SETTINGS, 0, 0) } == 0 {
                bail!("cannot open settings in the running instance");
            }
            return Ok(());
        }
    }
    let _instance = Instance::acquire()?;
    hyprsill_windows::set_dpi_awareness();
    let _apartment = hyprsill_render::ComApartment::new()?;
    let mut journal = Journal::open()?;
    journal.recover()?;
    if recover_only {
        eprintln!("Window recovery completed");
        return Ok(());
    }
    let path = config.unwrap_or(config_path()?);
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    };
    if !path.exists() {
        hyprsill_windows::ensure_parent(&path)?;
        // Do not overwrite an existing file, including one created concurrently by an editor.
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(EXAMPLE_CONFIG.as_bytes())?;
    }
    let config = Config::load(&path)?;
    let control = ControlWindow::new()?;
    let _console = ConsoleControl::new(control.hwnd)?;
    let mut app = app::App::new(control.hwnd, config, path.clone(), journal)?;
    app.enable_capture(experimental_capture);
    let _hooks = EventHooks::new(control.hwnd)?;
    let _watcher = ConfigWatcher::new(
        path.parent().context("config path has no parent")?,
        control.hwnd,
    )?;
    app.initialize()?;
    if settings_requested {
        app.open_settings()?;
    }
    eprintln!(
        "Hyprsill started. Config: {}. Exit: configured quit binding (default Win+Ctrl+Escape).",
        path.display()
    );
    app.run()
}

#[cfg(windows)]
fn main() {
    if let Err(error) = start() {
        eprintln!("Hyprsill: {error:#}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Hyprsill requires Windows 10 1507+ or Windows 11 x64.");
    std::process::exit(1);
}
