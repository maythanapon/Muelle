//! Keeps desktop icons where the user put them when the work areas change.
//!
//! Each time a bar or Dock reserves or releases a screen edge, Explorer
//! re-spaces the desktop's icons to the new work area. Going back and forth
//! is not lossless: icons that collide while squeezed land somewhere else
//! (seen with three displays: an icon jumped from the left column to the
//! other side of the screen). A background thread remembers the layout of
//! each display arrangement and, after the work areas change and settle,
//! puts back the icons Explorer moved. Icons the user moves while the work
//! areas stay put become the arrangement's new layout.
//!
//! Layouts belong to the displays, not to the work areas: a side Dock's
//! reserved edge differs by a few pixels from one start to the next, and
//! keying by it made every start look like a new arrangement, so nothing
//! was put back and the scrambled icons were learned instead.

use std::{
    collections::HashMap,
    env, fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{LPARAM, POINT, RECT},
        Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO},
        System::{
            Com::{
                CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, IServiceProvider,
            },
            Variant::VARIANT,
        },
        UI::Shell::{
            Common::ITEMIDLIST, FWF_AUTOARRANGE, IFolderView, IFolderView2, IShellBrowser,
            IShellWindows, SHGetNameFromIDList, SID_STopLevelBrowser, SIGDN_DESKTOPABSOLUTEPARSING,
            SVGIO_ALLVIEW, SVSI_POSITIONITEM, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
        },
    },
    core::{BOOL, Interface},
};

/// How often to look while the work areas have just changed...
const FAST: Duration = Duration::from_secs(1);
/// ...and otherwise.
const SLOW: Duration = Duration::from_secs(10);
/// Polls without any change before the desktop counts as settled, while the
/// work areas have just changed (`FAST` apart); otherwise one (`SLOW` apart),
/// so that a move of the user's is learned within about 20 s.
const SETTLED_POLLS: u32 = 3;
/// After the work areas change, icon moves within this long are Explorer's
/// (it can re-space the icons more than once), and are undone, not learned.
const GRACE: Duration = Duration::from_secs(60);
/// Layouts kept, one per display arrangement seen most recently.
const MAX_LAYOUTS: usize = 8;

type Layout = Vec<(String, POINT)>;

/// Starts the thread that keeps the icons in place, for the life of the process.
pub fn keep() {
    let _ = thread::Builder::new()
        .name("muelle-desktop-icons".into())
        .spawn(run);
}

fn run() {
    // SAFETY: Initializes COM for this thread, which it owns until exit.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let path = store_path();
    let mut layouts = path.as_ref().map(load).unwrap_or_default();
    let mut current: Option<(String, Layout)> = None;
    let mut changed_at = Instant::now();
    let mut restore_due = true;
    let mut stable = 0;
    loop {
        let wait = if changed_at.elapsed() < GRACE {
            FAST
        } else {
            SLOW
        };
        let Some((view, icons)) = read() else {
            thread::sleep(SLOW);
            continue;
        };
        let (arrangement, areas) = arrangement();
        match &current {
            Some((seen, _)) if *seen != areas => {
                changed_at = Instant::now();
                restore_due = true;
                stable = 0;
            }
            Some((_, seen)) if *seen != icons => stable = 0,
            Some(_) => stable += 1,
            None => {}
        }
        current = Some((areas, icons.clone()));
        let needed = if wait == FAST { SETTLED_POLLS } else { 1 };
        if stable < needed {
            thread::sleep(wait);
            continue;
        }
        let fresh = changed_at.elapsed() < GRACE;
        if let Some((_, saved)) = layouts.iter().find(|(key, _)| *key == arrangement)
            && (restore_due || fresh)
        {
            let moved = moved(saved, &icons);
            if !moved.is_empty() {
                let placed = place(&view, &moved);
                crate::log::line(&format!(
                    "iconos del escritorio: {placed} de {} devueltos a su sitio",
                    moved.len()
                ));
                current = None;
                stable = 0;
            }
            restore_due = false;
            thread::sleep(wait);
            continue;
        }
        restore_due = false;
        let known = layouts.iter().position(|(key, _)| *key == arrangement);
        if known.is_none_or(|index| layouts[index].1 != icons) {
            if let Some(index) = known {
                layouts.remove(index);
            }
            layouts.insert(0, (arrangement, icons));
            layouts.truncate(MAX_LAYOUTS);
            if let Some(path) = &path {
                save(path, &layouts);
            }
        }
        thread::sleep(wait);
    }
}

/// Icons of `saved` that are now elsewhere, with where they belong.
fn moved(saved: &Layout, now: &Layout) -> Layout {
    let now: HashMap<&str, POINT> = now.iter().map(|(name, at)| (name.as_str(), *at)).collect();
    saved
        .iter()
        .filter(|(name, at)| now.get(name.as_str()).is_some_and(|here| here != at))
        .cloned()
        .collect()
}

/// The desktop's folder view, unless Explorer is not running or the icons are
/// arranged automatically (positions mean nothing then), and its icons.
fn read() -> Option<(IFolderView, Layout)> {
    let view = desktop_view()?;
    if let Ok(flags) = view
        .cast::<IFolderView2>()
        .and_then(|v| unsafe { v.GetCurrentFolderFlags() })
        && flags & FWF_AUTOARRANGE.0 as u32 != 0
    {
        return None;
    }
    // SAFETY: Calls on a live folder view; each PIDL it returns is freed here.
    unsafe {
        let count = view.ItemCount(SVGIO_ALLVIEW).ok()?;
        let mut icons = Vec::with_capacity(count.max(0) as usize);
        for index in 0..count {
            let pidl = view.Item(index).ok()?;
            let at = view.GetItemPosition(pidl);
            let name = name(pidl);
            CoTaskMemFree(Some(pidl as *const _));
            if let (Ok(at), Some(name)) = (at, name) {
                icons.push((name, at));
            }
        }
        icons.sort_by(|a, b| a.0.cmp(&b.0));
        Some((view, icons))
    }
}

/// Moves each icon in `layout` to its position; returns how many were found.
fn place(view: &IFolderView, layout: &Layout) -> usize {
    let wanted: HashMap<&str, POINT> = layout
        .iter()
        .map(|(name, at)| (name.as_str(), *at))
        .collect();
    let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
    let mut points = Vec::new();
    // SAFETY: Calls on a live folder view; every PIDL is freed below.
    unsafe {
        let count = view.ItemCount(SVGIO_ALLVIEW).unwrap_or(0);
        for index in 0..count {
            let Ok(pidl) = view.Item(index) else { continue };
            match name(pidl).and_then(|name| wanted.get(name.as_str()).copied()) {
                Some(at) => {
                    pidls.push(pidl);
                    points.push(at);
                }
                None => CoTaskMemFree(Some(pidl as *const _)),
            }
        }
        if !pidls.is_empty() {
            let items: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| p.cast_const()).collect();
            let _ = view.SelectAndPositionItems(
                items.len() as u32,
                items.as_ptr(),
                Some(points.as_ptr()),
                SVSI_POSITIONITEM.0 as u32,
            );
        }
        for pidl in &pidls {
            CoTaskMemFree(Some(*pidl as *const _));
        }
    }
    pidls.len()
}

fn desktop_view() -> Option<IFolderView> {
    // SAFETY: Plain COM calls on this thread's apartment.
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        let desktop = VARIANT::from(0i32); // CSIDL_DESKTOP
        let root = VARIANT::default();
        let mut hwnd = 0;
        let found = windows
            .FindWindowSW(&desktop, &root, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)
            .ok()?;
        let browser: IShellBrowser = found
            .cast::<IServiceProvider>()
            .ok()?
            .QueryService(&SID_STopLevelBrowser)
            .ok()?;
        browser.QueryActiveShellView().ok()?.cast().ok()
    }
}

/// An icon's full parsing name (its path, or a shell item's GUID path), which
/// tells apart same-named icons from the user's and the public desktop.
fn name(pidl: *const ITEMIDLIST) -> Option<String> {
    // SAFETY: `pidl` is a live item of the desktop, the shell namespace root,
    // so it is also absolute; the returned string is freed here.
    unsafe {
        let text = SHGetNameFromIDList(pidl, SIGDN_DESKTOPABSOLUTEPARSING).ok()?;
        let name = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as *const _));
        name
    }
}

/// The displays' bounds, which a layout belongs to, and every display's
/// bounds and work area, whose changes make Explorer re-space the icons.
fn arrangement() -> (String, String) {
    let areas = work_areas();
    (displays(&areas), areas)
}

/// `work_areas` without the work areas: `[l,t,r,b|...]` becomes `[l,t,r,b]`.
fn displays(areas: &str) -> String {
    let mut text = String::new();
    let mut inside = false;
    for c in areas.chars() {
        match c {
            '|' => inside = true,
            ']' => {
                inside = false;
                text.push(c);
            }
            _ if !inside => text.push(c),
            _ => {}
        }
    }
    text
}

/// Every display's bounds and work area.
fn work_areas() -> String {
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the String passed below, alive for the enumeration.
        let text = unsafe { &mut *(data.0 as *mut String) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` has its size initialized.
        if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            let (m, w) = (info.rcMonitor, info.rcWork);
            text.push_str(&format!(
                "[{},{},{},{}|{},{},{},{}]",
                m.left, m.top, m.right, m.bottom, w.left, w.top, w.right, w.bottom
            ));
        }
        BOOL(1)
    }
    let mut text = String::new();
    // SAFETY: The callback only touches `text`, which outlives the call.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut text as isize));
    }
    text
}

fn store_path() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA").map(|folder| {
        PathBuf::from(folder)
            .join("Muelle")
            .join("desktop-icons.tsv")
    })
}

/// One line per icon: arrangement, x, y and name, separated by tabs. Lines
/// saved with work areas in the key count for their displays; of several
/// layouts for the same displays, the first (most recent) is kept.
fn load(path: &PathBuf) -> Vec<(String, Layout)> {
    let mut seen: Vec<String> = Vec::new();
    let mut layouts: Vec<(String, Layout)> = Vec::new();
    for line in fs::read_to_string(path).unwrap_or_default().lines() {
        let mut parts = line.splitn(4, '\t');
        let (Some(key), Some(x), Some(y), Some(name)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let (Ok(x), Ok(y)) = (x.parse(), y.parse()) else {
            continue;
        };
        let at = POINT { x, y };
        if !seen.iter().any(|old| old == key) {
            seen.push(key.to_owned());
        }
        let first = seen.iter().find(|old| displays(old) == displays(key));
        if first.is_some_and(|first| first != key) {
            continue;
        }
        let key = displays(key);
        match layouts.iter_mut().find(|(seen, _)| *seen == key) {
            Some((_, layout)) => layout.push((name.to_owned(), at)),
            None => layouts.push((key, vec![(name.to_owned(), at)])),
        }
    }
    layouts
}

fn save(path: &PathBuf, layouts: &[(String, Layout)]) {
    let mut text = String::new();
    for (key, layout) in layouts {
        for (name, at) in layout {
            text.push_str(&format!("{key}\t{}\t{}\t{name}\n", at.x, at.y));
        }
    }
    let temporary = path.with_extension("tmp");
    if fs::write(&temporary, text).is_ok() {
        let _ = fs::rename(&temporary, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }

    #[test]
    fn only_icons_that_moved_and_still_exist_are_put_back() {
        let saved = vec![
            ("a".to_owned(), at(10, 10)),
            ("b".to_owned(), at(10, 110)),
            ("gone".to_owned(), at(10, 210)),
        ];
        let now = vec![
            ("a".to_owned(), at(10, 10)),
            ("b".to_owned(), at(900, 40)),
            ("new".to_owned(), at(10, 310)),
        ];
        assert_eq!(moved(&saved, &now), vec![("b".to_owned(), at(10, 110))]);
    }

    #[test]
    fn layouts_belong_to_the_displays_not_the_work_areas() {
        assert_eq!(
            displays("[0,0,2560,1440|0,28,2493,1440][-1920,0,0,1080|-1700,28,0,998]"),
            "[0,0,2560,1440][-1920,0,0,1080]"
        );
    }

    #[test]
    fn old_files_keep_the_most_recent_layout_per_display() {
        let path = env::temp_dir().join(format!("muelle-icons-old-{}.tsv", std::process::id()));
        let written = fs::write(
            &path,
            "[0,0,9,9|0,28,7,9]\t1\t2\ta\n\
             [0,0,9,9|0,28,7,9]\t3\t4\tb\n\
             [0,0,9,9|0,28,8,9]\t5\t6\ta\n",
        );
        assert!(written.is_ok());
        assert_eq!(
            load(&path),
            vec![(
                "[0,0,9,9]".to_owned(),
                vec![("a".to_owned(), at(1, 2)), ("b".to_owned(), at(3, 4))]
            )]
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn layouts_survive_a_save_and_load() {
        let path = env::temp_dir().join(format!("muelle-icons-{}.tsv", std::process::id()));
        let layouts = vec![
            (
                "[0,0,9,9]".to_owned(),
                vec![("C:\\a b.lnk".to_owned(), at(1933, 30))],
            ),
            (
                "[0,0,8,8]".to_owned(),
                vec![("::{20D04FE0}".to_owned(), at(-5, 7))],
            ),
        ];
        save(&path, &layouts);
        assert_eq!(load(&path), layouts);
        let _ = fs::remove_file(path);
    }
}
