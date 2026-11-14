//! Package files: atomic writes and bounded, safe archive reads.
use std::{io::Read, path::Path};
use zip::ZipArchive;

/// Largest package file and largest expanded content.
pub const MAX_PACKAGE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 16 * crate::MAX_OBJECTS + 8;

/// Write `path` through a temporary file next to it, renamed into place when complete.
pub fn atomic_write(path: &Path, write: impl FnOnce(&mut std::fs::File) -> Result<(), String>) -> Result<(), String> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = path.file_name().ok_or("Invalid output path")?.to_string_lossy();
    let tmp = parent.join(format!(".{name}.{}.tmp", crate::new_id()));
    let result = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|e| e.to_string())?;
        write(&mut f)?;
        f.sync_all().map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

pub fn open_archive(path: &Path) -> Result<ZipArchive<std::fs::File>, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("Cannot open the package: {e}"))?;
    if f.metadata().map_err(|e| e.to_string())?.len() > MAX_PACKAGE_BYTES {
        return Err("The package is larger than the 2 GiB bridge limit".into());
    }
    let mut z = ZipArchive::new(f).map_err(|e| format!("Not a bridge package: {e}"))?;
    if z.len() > MAX_ENTRIES {
        return Err("Too many package entries".into());
    }
    let mut total = 0u64;
    let mut names = std::collections::HashSet::new();
    for i in 0..z.len() {
        let entry = z.by_index(i).map_err(|e| e.to_string())?;
        if entry.enclosed_name().is_none() || entry.name().contains('\\') || !names.insert(entry.name().to_string()) {
            return Err("Unsafe or duplicate package entry".into());
        }
        total = total.checked_add(entry.size()).ok_or("Package size overflow")?;
        if total > MAX_PACKAGE_BYTES {
            return Err("The expanded package is larger than the 2 GiB bridge limit".into());
        }
    }
    Ok(z)
}

/// Whether the archive has an entry called `name`.
pub fn has_entry(z: &ZipArchive<std::fs::File>, name: &str) -> bool {
    z.index_for_name(name).is_some()
}

pub fn read_entry(z: &mut ZipArchive<std::fs::File>, name: &str, limit: u64) -> Result<Vec<u8>, String> {
    let f = z.by_name(name).map_err(|e| format!("{name}: {e}"))?;
    if f.size() > limit {
        return Err(format!("Package entry too large: {name}"));
    }
    let mut bytes = Vec::with_capacity(f.size() as usize);
    f.take(limit + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err(format!("Package entry exceeds its declared size: {name}"));
    }
    Ok(bytes)
}
