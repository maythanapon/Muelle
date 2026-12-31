//! Apps whose windows belong to a helper program of theirs: Steam's are
//! `steamwebhelper.exe`'s, several folders below `steam.exe`. Opened on its
//! own, the helper does nothing (issue #370).

use std::path::Path;

use super::{is_program, normalize_id};

/// How many folders above its own a helper's app is looked for.
const MAX_FOLDERS_UP: usize = 5;

/// The app that a program belongs to, as an id (see [`normalize_id`]): the
/// program itself, or the app it is the helper of.
#[must_use]
pub fn program_id(image: &str) -> String {
    let id = normalize_id(image);
    helped_app(&id, Path::is_file).unwrap_or(id)
}

/// `x.exe` above the folder of `xhelper.exe` or `xwebhelper.exe`. Only a
/// program with such a name reaches the disk.
fn helped_app(id: &str, exists: impl Fn(&Path) -> bool) -> Option<String> {
    if !is_program(id) {
        return None;
    }
    let path = Path::new(id);
    let helper = path.file_stem()?.to_str()?.strip_suffix("helper")?;
    let app = helper.strip_suffix("web").unwrap_or(helper);
    let app = app.trim_end_matches(['-', '_', ' ']);
    if app.is_empty() {
        return None;
    }
    path.ancestors()
        .skip(1)
        .take(MAX_FOLDERS_UP + 1)
        .map(|folder| folder.join(format!("{app}.exe")))
        .find(|program| exists(program))
        .and_then(|program| program.to_str().map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_of(id: &str, installed: &str) -> Option<String> {
        helped_app(id, |path| path == Path::new(installed))
    }

    #[test]
    fn a_helper_belongs_to_the_app_above_it() {
        let steam = r"c:\program files (x86)\steam\steam.exe";
        let helper = r"c:\program files (x86)\steam\bin\cef\cef.win7x64\steamwebhelper.exe";
        assert_eq!(app_of(helper, steam).as_deref(), Some(steam));
        // Without its app there, it stays what it is.
        assert_eq!(app_of(helper, r"c:\other\steam.exe"), None);
    }

    #[test]
    fn other_programs_stay_what_they_are() {
        let steam = r"c:\steam\steam.exe";
        for id in [
            steam,
            r"c:\steam\steamapps\common\game\game.exe",
            r"c:\steam\bin\helper.exe",
            r"c:\steam\bin\webhelper.exe",
            "shell:AppsFolder\\Steam!helper",
        ] {
            assert_eq!(
                helped_app(id, |path| path == Path::new(steam)),
                None,
                "{id}"
            );
        }
    }
}
