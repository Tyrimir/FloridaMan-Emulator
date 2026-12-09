//! Clears the shader cache of a translator that is gone (`crate::shader_cache`).
//!
//! An entry's key holds the translator that made it, so a changed translator never serves an old
//! translation, but nothing took the old ones away: each change left some 3 GB behind (2.5 GB of
//! 3.4 GB in the cache after one merge). The translator's code is noted in the folder
//! ([`ID_FILE`]); a start that finds another moves the folder aside at once (nothing reads or writes
//! it yet) and deletes it on a thread of its own. One a run ended before deleting is deleted by the next.
//!
//! The note is of the translator's code only ([`code_id`]), not of the run's settings and switches
//! the full key also takes: a run with a translator switch set keeps the other runs' entries.
//! shortcut: entries of a switch set once stay until the code changes, which every update does.

use std::path::{Path, PathBuf};

/// The file in the shader cache's folder that names the translator its entries are of.
pub const ID_FILE: &str = "translator.id";

/// What `crate::shader_cache` hashes of the translator's code (its sources, its entries' encoding
/// and the package version), in hex.
fn code_id() -> String {
    let mut hash = blake3::Hasher::new();
    for source in larp_shader::sources().iter().copied().chain([include_str!("shader_cache.rs")]) {
        hash.update(&(source.len() as u64).to_le_bytes());
        hash.update(source.as_bytes());
    }
    hash.update(env!("CARGO_PKG_VERSION").as_bytes());
    hash.finalize().to_hex().to_string()
}

/// Before the shader cache in `dir` is opened: when `dir` holds another translator's entries, moves
/// them aside and deletes them in the background. A folder without a note (its first run with this)
/// is only noted: what it holds may be this translator's.
pub fn clear_old_translations(dir: &Path) {
    let mut old = left_aside(dir);
    old.extend(set_aside(dir, &code_id()));
    if old.is_empty() {
        return;
    }
    let spawned = std::thread::Builder::new().name("larp-shader-prune".into()).spawn(move || {
        crate::host::set_thread_priority(-1);
        for old in old {
            match std::fs::remove_dir_all(&old) {
                Ok(()) => tracing::info!(folder = %old.display(), "shader cache: removed an older translator's entries"),
                Err(e) => tracing::warn!(folder = %old.display(), "shader cache: an older translator's entries not removed: {e}"),
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("shader cache: no thread to remove an older translator's entries: {e}");
    }
}

/// Folders an earlier run set aside ([`set_aside`]) and ended before deleting.
fn left_aside(dir: &Path) -> Vec<PathBuf> {
    let (Some(parent), Some(name)) = (dir.parent(), dir.file_name().and_then(|n| n.to_str())) else {
        return Vec::new();
    };
    let prefix = format!("{name}-old-");
    let Ok(folders) = std::fs::read_dir(parent) else { return Vec::new() };
    folders
        .filter_map(Result::ok)
        .filter(|f| f.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|f| f.file_name().to_str().is_some_and(|n| n.starts_with(&prefix)))
        .map(|f| f.path())
        .collect()
}

/// Notes `id` in `dir`, first moving `dir` aside when it is noted with another id. The folder set aside,
/// if one was.
fn set_aside(dir: &Path, id: &str) -> Option<PathBuf> {
    let noted = std::fs::read_to_string(dir.join(ID_FILE)).ok();
    if noted.as_deref().map(str::trim) == Some(id) {
        return None;
    }
    let mut aside = None;
    if noted.is_some() {
        let name = format!("{}-old-{}", dir.file_name()?.to_str()?, std::process::id());
        let to = dir.with_file_name(name);
        match std::fs::rename(dir, &to) {
            Ok(()) => aside = Some(to),
            Err(e) => {
                // Another run may have it open: left, and noted again at the next start.
                tracing::warn!(folder = %dir.display(), "shader cache: an older translator's entries not set aside: {e}");
                return None;
            }
        }
    }
    if let Err(e) = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(dir.join(ID_FILE), id)) {
        tracing::warn!(folder = %dir.display(), "shader cache: the translator not noted: {e}");
    }
    aside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_set_aside_only_when_noted_with_another_translator() {
        let root = std::env::temp_dir().join(format!("larp-shaderprune-{}", std::process::id()));
        let dir = root.join("shaders");
        std::fs::create_dir_all(dir.join("00")).unwrap();
        std::fs::write(dir.join("00").join("entry"), b"x").unwrap();
        // Not noted yet: only noted, the entry stays.
        assert_eq!(set_aside(&dir, "one"), None);
        assert!(dir.join("00").join("entry").is_file());
        // The same translator: nothing happens.
        assert_eq!(set_aside(&dir, "one"), None);
        assert!(dir.join("00").join("entry").is_file());
        // Another: the old entries are set aside, the folder is fresh and noted.
        let aside = set_aside(&dir, "two").expect("set aside");
        assert!(aside.join("00").join("entry").is_file());
        assert!(!dir.join("00").exists());
        assert_eq!(std::fs::read_to_string(dir.join(ID_FILE)).unwrap(), "two");
        // A run that ended before deleting it leaves it for the next to find.
        assert_eq!(left_aside(&dir), [aside]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_code_id_is_stable_within_a_build() {
        assert_eq!(code_id(), code_id());
        assert_eq!(code_id().len(), 64);
    }
}
