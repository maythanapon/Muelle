//! The user's own font for the date: what is accepted, and the copy Muelle
//! keeps, so that moving or deleting the original changes nothing.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// The day's letters, unless the user picks others.
pub const DISPLAY: &[u8] = include_bytes!("../../../../assets/fonts/Researcher-Bold.woff2");
/// The date and the time, and the day in its plain style.
pub const TEXT: &[u8] = include_bytes!("../../../../assets/fonts/Inter-Date.woff2");

/// The largest file accepted.
pub const MAX_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Not a TTF, OTF, WOFF or WOFF2 font, too large, or unreadable.
    Format,
    /// The copy could not be written.
    Save,
}

impl Problem {
    /// The name Settings knows it by.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Format => "format",
            Self::Save => "save",
        }
    }
}

/// The extension for a file starting with these bytes; the name says nothing.
fn kind(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0, 1, 0, 0, ..] | [b't', b'r', b'u', b'e', ..] => Some("ttf"),
        [b'O', b'T', b'T', b'O', ..] => Some("otf"),
        [b'w', b'O', b'F', b'F', ..] => Some("woff"),
        [b'w', b'O', b'F', b'2', ..] => Some("woff2"),
        _ => None,
    }
}

/// The font in `path`, and its extension.
pub fn read(path: &Path) -> Result<(Vec<u8>, &'static str), Problem> {
    let length = fs::metadata(path).map_err(|_| Problem::Format)?.len();
    if length > MAX_BYTES {
        return Err(Problem::Format);
    }
    let bytes = fs::read(path).map_err(|_| Problem::Format)?;
    let kind = kind(&bytes).ok_or(Problem::Format)?;
    Ok((bytes, kind))
}

fn folder() -> PathBuf {
    PathBuf::from(env::var_os("APPDATA").unwrap_or_default())
        .join("Muelle")
        .join("fonts")
}

/// Keeps a copy of `source` and returns its path. Older copies go, except
/// `current`, which the settings still name until the new one is saved.
pub fn import(source: &Path, current: Option<&Path>) -> Result<PathBuf, Problem> {
    import_into(&folder(), source, current)
}

fn import_into(folder: &Path, source: &Path, current: Option<&Path>) -> Result<PathBuf, Problem> {
    let (bytes, extension) = read(source)?;
    // Named by content (FNV-1a): another font is always another path.
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    let copy = folder.join(format!("date-{hash:016x}.{extension}"));
    fs::create_dir_all(folder).map_err(|_| Problem::Save)?;
    fs::write(&copy, bytes).map_err(|_| Problem::Save)?;
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let ours = entry.file_name().to_string_lossy().starts_with("date-");
        if ours && path != copy && Some(path.as_path()) != current {
            // A copy left behind costs only its space.
            let _ = fs::remove_file(path);
        }
    }
    Ok(copy)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_font_in_use_and_refuses_what_is_not_one() {
        let base = env::temp_dir().join(format!("muelle-date-font-{}", std::process::id()));
        let kept = base.join("kept");
        fs::create_dir_all(&base).unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = base.join(name);
            fs::write(&path, bytes).unwrap();
            path
        };
        let first = import_into(&kept, &file("a.ttf", b"wOF2 one"), None).unwrap();
        assert_eq!(first.extension().unwrap(), "woff2");
        let second = import_into(&kept, &file("b.otf", b"OTTO two"), Some(&first)).unwrap();
        assert!(first.exists() && second.exists());
        let third = import_into(&kept, &file("c.otf", b"OTTO three"), Some(&second)).unwrap();
        assert!(!first.exists() && second.exists() && third.exists());
        let page = import_into(&kept, &file("d.ttf", b"<html>"), Some(&third));
        assert_eq!(page, Err(Problem::Format));
        assert!(third.exists());
        fs::remove_dir_all(base).unwrap();
    }
}
