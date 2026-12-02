use std::{fs, io::Write, os::windows::ffi::OsStrExt, path::Path};

use anyhow::{Context, Result, ensure};
use hyprsill_core::Config;
use windows_sys::Win32::Storage::FileSystem::*;

use crate::{ensure_parent, last_error, validate_bindings};

/// Replace a validated configuration, retaining the previous bytes as .bak.
/// Refuse to overwrite edits made since the settings window was opened.
pub fn save_config(path: &Path, config: &Config, expected: &[u8]) -> Result<Vec<u8>> {
    validate_bindings(&config.bindings)?;
    let bytes = config.to_toml()?.into_bytes();
    let current = fs::read(path).context("read current configuration")?;
    ensure!(
        current == expected,
        "Ayar dosyası dışarıdan değişti. Pencereyi kapatıp yeniden açın; değişikliklerinizin üzerine yazılmadı."
    );
    ensure_parent(path)?;
    let temporary = path.with_extension(format!("toml.{}.tmp", std::process::id()));
    let mut created = false;
    let operation = (|| -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .context("create temporary settings file")?;
        created = true;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        ensure!(
            fs::read(path)? == expected,
            "Ayar dosyası kaydetme sırasında değişti; yeniden açın."
        );
        let backup = path.with_extension("toml.bak");
        // A failed backup must not replace the original configuration.
        fs::write(&backup, &current).context("back up previous configuration")?;
        let from: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        if unsafe {
            MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(last_error("replace configuration"));
        }
        Ok(())
    })();
    if operation.is_err() && created {
        let _ = fs::remove_file(&temporary);
    }
    operation.map(|_| bytes)
}
