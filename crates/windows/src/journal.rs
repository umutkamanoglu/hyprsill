use std::{collections::BTreeMap, mem::size_of, path::PathBuf};

use anyhow::{Context, Result, ensure};
use hyprsill_core::{Rect, WindowId};
use serde::{Deserialize, Serialize};
use windows_sys::Win32::{
    Foundation::*, Storage::FileSystem::*, System::SystemInformation::GetTickCount64,
    UI::WindowsAndMessaging::*,
};

use crate::{
    class_name, ensure_parent, handle, last_error, process_signature, rect, to_win_rect, wide,
};

const PROPERTY: &str = "Hyprsill.Recovery.v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedWindow {
    pub id: WindowId,
    pub pid: u32,
    pub created: u64,
    pub class: String,
    pub token: u64,
    pub style: u32,
    pub placement: Placement,
    pub hidden: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Placement {
    pub flags: u32,
    pub show: u32,
    pub min: [i32; 2],
    pub max: [i32; 2],
    pub normal: Rect,
}

impl SavedWindow {
    fn capture(id: WindowId) -> Result<Self> {
        let (pid, created) = process_signature(id).context("cannot query window process")?;
        unsafe {
            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            ensure!(
                GetWindowPlacement(handle(id), &mut placement) != 0,
                "cannot capture window placement"
            );
            let token = (GetTickCount64() ^ created ^ id).max(1);
            ensure!(
                SetPropW(
                    handle(id),
                    wide(PROPERTY).as_ptr(),
                    token as usize as HANDLE
                ) != 0,
                "cannot mark window for recovery (possibly elevated)"
            );
            Ok(Self {
                id,
                pid,
                created,
                class: class_name(id),
                token,
                style: GetWindowLongPtrW(handle(id), GWL_STYLE) as u32,
                placement: Placement {
                    flags: placement.flags,
                    show: placement.showCmd,
                    min: [placement.ptMinPosition.x, placement.ptMinPosition.y],
                    max: [placement.ptMaxPosition.x, placement.ptMaxPosition.y],
                    normal: crate::from_win_rect(placement.rcNormalPosition),
                },
                hidden: false,
            })
        }
    }

    pub fn matches(&self) -> bool {
        if class_name(self.id) != self.class {
            return false;
        }
        let Some((pid, created)) = process_signature(self.id) else {
            return false;
        };
        pid == self.pid
            && created == self.created
            && unsafe {
                GetPropW(handle(self.id), wide(PROPERTY).as_ptr()) as usize as u64 == self.token
            }
    }

    pub fn restore(&self) -> Result<()> {
        if !self.matches() {
            return Ok(());
        }
        unsafe {
            SetLastError(0);
            let mask = WS_CAPTION | WS_THICKFRAME;
            let current = GetWindowLongPtrW(handle(self.id), GWL_STYLE) as u32;
            let restored = (current & !mask) | (self.style & mask);
            let previous = SetWindowLongPtrW(handle(self.id), GWL_STYLE, restored as isize);
            ensure!(
                previous != 0 || GetLastError() == 0,
                "cannot restore window style"
            );
            let placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                flags: self.placement.flags | WPF_ASYNCWINDOWPLACEMENT,
                showCmd: self.placement.show,
                ptMinPosition: POINT {
                    x: self.placement.min[0],
                    y: self.placement.min[1],
                },
                ptMaxPosition: POINT {
                    x: self.placement.max[0],
                    y: self.placement.max[1],
                },
                rcNormalPosition: to_win_rect(self.placement.normal),
            };
            ensure!(
                SetWindowPlacement(handle(self.id), &placement) != 0,
                "cannot restore placement"
            );
            ensure!(
                SetWindowPos(
                    handle(self.id),
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE
                        | SWP_NOSIZE
                        | SWP_NOZORDER
                        | SWP_NOACTIVATE
                        | SWP_FRAMECHANGED
                        | SWP_ASYNCWINDOWPOS
                ) != 0,
                "cannot restore frame"
            );
            if self.hidden {
                ShowWindowAsync(handle(self.id), SW_SHOWNA);
            }
            RemovePropW(handle(self.id), wide(PROPERTY).as_ptr());
        }
        Ok(())
    }
}

pub struct Journal {
    pub entries: BTreeMap<WindowId, SavedWindow>,
    path: PathBuf,
}

impl Journal {
    pub fn open() -> Result<Self> {
        let path =
            PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA unavailable")?)
                .join("hyprsill")
                .join("recovery.json");
        ensure_parent(&path)?;
        let entries = if path.exists() {
            serde_json::from_slice(&std::fs::read(&path)?)
                .context("invalid recovery journal; leaving it untouched")?
        } else {
            BTreeMap::new()
        };
        Ok(Self { entries, path })
    }

    pub fn recover(&mut self) -> Result<()> {
        let mut failed = BTreeMap::new();
        for (id, saved) in &self.entries {
            if let Err(error) = saved.restore() {
                eprintln!("Recovery {id}: {error:#}");
                failed.insert(*id, saved.clone());
            }
        }
        self.entries = failed;
        self.flush()?;
        ensure!(
            self.entries.is_empty(),
            "some windows could not be restored; recovery journal retained"
        );
        Ok(())
    }

    pub fn track(&mut self, id: WindowId) -> Result<()> {
        if self.entries.contains_key(&id) {
            return Ok(());
        }
        let saved = SavedWindow::capture(id)?;
        self.entries.insert(id, saved);
        if let Err(error) = self.flush() {
            self.entries.remove(&id);
            unsafe {
                RemovePropW(handle(id), wide(PROPERTY).as_ptr());
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn mark_hidden(&mut self, id: WindowId, hidden: bool) -> Result<()> {
        if let Some(saved) = self.entries.get_mut(&id) {
            if saved.hidden != hidden {
                saved.hidden = hidden;
                self.flush()?;
            }
        }
        Ok(())
    }

    pub fn original_style(&self, id: WindowId) -> Option<u32> {
        self.entries.get(&id).map(|w| w.style)
    }

    pub fn forget(&mut self, id: WindowId) -> Result<()> {
        self.entries.remove(&id);
        self.flush()
    }

    pub fn release(&mut self, id: WindowId) -> Result<()> {
        if let Some(saved) = self.entries.get(&id) {
            saved.restore()?;
        }
        self.forget(id)
    }

    pub fn flush(&self) -> Result<()> {
        let temp = self.path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(&self.entries)?;
        {
            use std::io::Write;
            let mut file = std::fs::File::create(&temp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        let temp_wide: Vec<u16> = temp.as_os_str().encode_wide().chain(Some(0)).collect();
        let path_wide: Vec<u16> = self.path.as_os_str().encode_wide().chain(Some(0)).collect();
        if unsafe {
            MoveFileExW(
                temp_wide.as_ptr(),
                path_wide.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(last_error("replace recovery journal"));
        }
        Ok(())
    }
}

use std::os::windows::ffi::OsStrExt;

impl Drop for Journal {
    fn drop(&mut self) {
        if let Err(error) = self.recover() {
            eprintln!("Window restoration incomplete: {error:#}");
        }
    }
}

pub fn clamp_to_monitor(rect: Rect, work: Rect) -> Rect {
    let width = rect.width.min(work.width).max(1);
    let height = rect.height.min(work.height).max(1);
    Rect {
        x: rect.x.clamp(work.x, work.x + (work.width - width).max(0)),
        y: rect.y.clamp(work.y, work.y + (work.height - height).max(0)),
        width,
        height,
    }
}

pub fn current_rect(id: WindowId) -> Rect {
    rect(id).unwrap_or_default()
}
