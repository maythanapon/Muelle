//! The shelf: copies of files dropped on the menu bar or on the Dock's card,
//! kept there to be dragged into another app later.
//!
//! Each copy lives in `%LOCALAPPDATA%\Muelle\Shelf\<id>\`, under its own
//! name, so a file dragged out keeps it. The copies are deleted when they are
//! removed, when the shelf is turned off and when the dock quits; a dock that
//! crashed deletes what was left when it starts again (`reset`).
//!
//! Copies and thumbnails are made on a worker thread, never on the UI thread;
//! the bar hears of every change through [`CHANGED`]. Files can also come by
//! themselves, from the folders `shelf_watch` follows: new captures and
//! downloaded images ([`add_found`]).

use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering},
    },
    thread,
    time::Instant,
};

use muelle_shell::icons::IconImage;
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};

/// Posted to each listener's window whenever the shelf changes.
pub const CHANGED: u32 = WM_APP + 56;
/// The largest file the shelf copies: a few photos, documents or a short
/// video fit; copying more would keep the disk busy for too long.
pub const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
/// All the copies together, so the shelf cannot fill the disk.
pub const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// As many as its popup shows at once.
pub const MAX_ITEMS: usize = 16;
/// Pixels of each thumbnail: crisp at the popup's size on a 200 % display.
const THUMBNAIL_PIXELS: u32 = 96;
/// Files looked at to decide whether a drag carries anything to keep.
const PEEK: usize = 32;

/// Why some of the files last dropped were not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skipped {
    /// Over [`MAX_FILE_BYTES`].
    TooLarge,
    /// The shelf had no room left: [`MAX_ITEMS`] or [`MAX_TOTAL_BYTES`].
    Full,
    /// Folders are not copied.
    Folder,
    /// The file could not be read or copied.
    Failed,
}

/// A thumbnail, compared by identity: the bar redraws when one arrives,
/// without comparing pixels on every refresh.
#[derive(Clone, Debug)]
pub struct Thumbnail(pub Arc<IconImage>);

impl PartialEq for Thumbnail {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Where a file on the shelf came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Dropped on the bar or on the Dock's card.
    Dropped,
    /// A new capture in the screenshots folder.
    Screenshot,
    /// A new image in Downloads.
    Download,
}

/// A file that came by itself and is ready on the shelf: the island tells of
/// it and the capsule pulses. `serial` tells one arrival from the next.
#[derive(Clone, Debug, PartialEq)]
pub struct Arrival {
    pub serial: u64,
    /// When it was ready.
    pub at: Instant,
    pub source: Source,
    pub name: String,
    pub thumbnail: Option<Thumbnail>,
}

/// What the bar shows of a file on the shelf.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: u64,
    pub name: String,
    /// Still being copied: it cannot be opened or dragged yet.
    pub copying: bool,
    pub thumbnail: Option<Thumbnail>,
}

/// The shelf as the bar draws it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// The newest first.
    pub items: Vec<Item>,
    /// Why files of the last drop were left out, until the shelf changes.
    pub skipped: Option<Skipped>,
    /// The last file that came by itself, once ready.
    pub arrival: Option<Arrival>,
}

struct Entry {
    item: Item,
    /// The copy, inside `root()`.
    path: PathBuf,
    bytes: u64,
    source: Source,
}

struct State {
    /// The oldest first, as they were added.
    entries: Vec<Entry>,
    next_id: u64,
    skipped: Option<Skipped>,
    arrival: Option<Arrival>,
    next_arrival: u64,
}

static STATE: Mutex<State> = Mutex::new(State {
    entries: Vec::new(),
    next_id: 1,
    skipped: None,
    arrival: None,
    next_arrival: 1,
});
/// The windows told of changes, by `Listener`; 0 for none.
static LISTENERS: [AtomicIsize; 2] = [AtomicIsize::new(0), AtomicIsize::new(0)];
/// The file of the shelf being dragged out, 0 for none: the bar must not take
/// it back, nor may it give way to another.
static DRAGGING: AtomicU64 = AtomicU64::new(0);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn root() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("LOCALAPPDATA")?).join("Muelle\\Shelf"))
}

/// Who shows the shelf.
#[derive(Clone, Copy, Debug)]
pub enum Listener {
    /// The primary bar.
    MenuBar,
    /// The Dock's card.
    Dock,
}

/// Tells `window` of every change from now on; 0 stops telling.
pub fn set_listener(listener: Listener, window: isize) {
    LISTENERS[listener as usize].store(window, Ordering::Relaxed);
}

fn notify() {
    for window in LISTENERS
        .iter()
        .map(|window| window.load(Ordering::Relaxed))
    {
        if window == 0 {
            continue;
        }
        // SAFETY: Posting a scalar message to our own window; one that is
        // gone makes the call fail harmlessly.
        unsafe {
            let _ = PostMessageW(Some(HWND(window as *mut _)), CHANGED, WPARAM(0), LPARAM(0));
        }
    }
}

/// What the bar draws.
pub fn snapshot() -> Snapshot {
    let state = state();
    Snapshot {
        items: state
            .entries
            .iter()
            .rev()
            .map(|entry| entry.item.clone())
            .collect(),
        skipped: state.skipped,
        arrival: state.arrival.clone(),
    }
}

/// Whether a drag of `paths` carries a file to keep. Folders alone do not,
/// nor does a file dragged out of the shelf itself.
pub fn accepts(paths: &[String]) -> bool {
    DRAGGING.load(Ordering::Relaxed) == 0
        && paths
            .iter()
            .take(PEEK)
            .any(|path| fs::metadata(path).is_ok_and(|meta| meta.is_file()))
}

/// What a dropped path is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    File(u64),
    Folder,
    Missing,
}

/// The `candidates` that fit on a shelf already holding `items` copies of
/// `bytes` in all, with their sizes, and why the first left out was. Files
/// that fit are kept even when an earlier one did not.
fn admit(
    candidates: Vec<(String, Kind)>,
    mut items: usize,
    mut bytes: u64,
) -> (Vec<(String, u64)>, Option<Skipped>) {
    let mut taken = Vec::new();
    let mut skipped = None;
    for (path, kind) in candidates {
        let reason = match kind {
            Kind::Folder => Some(Skipped::Folder),
            Kind::Missing => Some(Skipped::Failed),
            Kind::File(size) if size > MAX_FILE_BYTES => Some(Skipped::TooLarge),
            Kind::File(size)
                if items >= MAX_ITEMS || bytes.saturating_add(size) > MAX_TOTAL_BYTES =>
            {
                Some(Skipped::Full)
            }
            Kind::File(size) => {
                items += 1;
                bytes += size;
                taken.push((path, size));
                None
            }
        };
        skipped = skipped.or(reason);
    }
    (taken, skipped)
}

/// A file on the shelf, as `displaced` weighs it.
#[derive(Clone, Copy)]
struct Held {
    id: u64,
    bytes: u64,
    /// It came by itself: it may give way to a newer file.
    yields: bool,
}

/// The files of `shelf` (the oldest first) that give way so files of `wanted`
/// bytes fit: the oldest that came by themselves, never one the user dropped,
/// and none for a file that would not fit even so.
fn displaced(mut shelf: Vec<Held>, wanted: impl Iterator<Item = u64>) -> Vec<u64> {
    let mut out = Vec::new();
    for size in wanted.filter(|&size| size <= MAX_FILE_BYTES) {
        let mut left = shelf.clone();
        let mut going = Vec::new();
        let fits = loop {
            let bytes: u64 = left.iter().map(|held| held.bytes).sum();
            if left.len() < MAX_ITEMS && bytes.saturating_add(size) <= MAX_TOTAL_BYTES {
                break true;
            }
            let Some(oldest) = left.iter().position(|held| held.yields) else {
                break false;
            };
            going.push(left.remove(oldest).id);
        };
        if fits {
            out.append(&mut going);
            shelf = left;
            shelf.push(Held {
                id: 0,
                bytes: size,
                yields: false,
            });
        }
    }
    out
}

/// A copy to make on the worker.
struct Job {
    id: u64,
    source: PathBuf,
    target: PathBuf,
}

fn kind(path: &str) -> Kind {
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() => Kind::Folder,
        Ok(meta) => Kind::File(meta.len()),
        Err(_) => Kind::Missing,
    }
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(
        || path.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Whether a file of `name` and `bytes` is already on the shelf: one found
/// again, or a copy dragged out of the shelf into a followed folder.
fn kept<'a>(mut shelf: impl Iterator<Item = (&'a str, u64)>, name: &str, bytes: u64) -> bool {
    shelf.any(|(kept, size)| size == bytes && kept.eq_ignore_ascii_case(name))
}

/// Keeps copies of the files among `paths` that fit, copying them on a
/// worker. Reads only their sizes here.
pub fn add(paths: Vec<String>) {
    if DRAGGING.load(Ordering::Relaxed) != 0 {
        return;
    }
    let candidates = paths
        .into_iter()
        .map(|path| {
            let kind = kind(&path);
            (path, kind)
        })
        .collect();
    keep(candidates, Source::Dropped, || true);
}

/// Keeps a copy of `path`, a new file in a followed folder, unless it is
/// already on the shelf. What is left out only goes to the log: the user
/// did not drop it. Nothing is kept once `stopped`: whoever sets it may empty
/// the shelf right after.
pub fn add_found(path: &Path, source: Source, stopped: &AtomicBool) {
    let path = path.to_string_lossy().into_owned();
    let kind = kind(&path);
    if let Kind::File(bytes) = kind {
        let name = file_name(&path);
        let state = state();
        let shelf = state
            .entries
            .iter()
            .map(|entry| (entry.item.name.as_str(), entry.bytes));
        if kept(shelf, &name, bytes) {
            return;
        }
    }
    keep(vec![(path, kind)], source, || {
        !stopped.load(Ordering::Acquire)
    });
}

/// `still` is asked with the shelf locked, just before anything changes.
fn keep(candidates: Vec<(String, Kind)>, source: Source, still: impl Fn() -> bool) {
    let Some(root) = root() else {
        return;
    };
    let mut gone = Vec::new();
    let jobs: Vec<Job> = {
        let mut state = state();
        if !still() {
            return;
        }
        let dragged = DRAGGING.load(Ordering::Relaxed);
        let shelf = state
            .entries
            .iter()
            .map(|entry| Held {
                id: entry.item.id,
                bytes: entry.bytes,
                yields: entry.source != Source::Dropped && entry.item.id != dragged,
            })
            .collect();
        let wanted = candidates.iter().filter_map(|(_, kind)| match kind {
            Kind::File(size) => Some(*size),
            Kind::Folder | Kind::Missing => None,
        });
        for id in displaced(shelf, wanted) {
            if let Some(at) = state.entries.iter().position(|entry| entry.item.id == id) {
                gone.push(state.entries.remove(at));
            }
        }
        let bytes = state.entries.iter().map(|entry| entry.bytes).sum();
        let (taken, skipped) = admit(candidates.clone(), state.entries.len(), bytes);
        if source == Source::Dropped {
            state.skipped = skipped;
        } else if let Some(reason) = skipped {
            let names: Vec<&str> = candidates.iter().map(|(path, _)| path.as_str()).collect();
            muelle_shell::log::line(&format!(
                "estantería: no se añadió {names:?} ({source:?}): {reason:?}"
            ));
        }
        taken
            .into_iter()
            .map(|(path, bytes)| {
                let id = state.next_id;
                state.next_id += 1;
                let name = file_name(&path);
                let target = root.join(id.to_string()).join(&name);
                state.entries.push(Entry {
                    item: Item {
                        id,
                        name,
                        copying: true,
                        thumbnail: None,
                    },
                    path: target.clone(),
                    bytes,
                    source,
                });
                Job {
                    id,
                    source: PathBuf::from(path),
                    target,
                }
            })
            .collect()
    };
    // One still being copied is deleted by its worker (see `remove`).
    for entry in gone.iter().filter(|entry| !entry.item.copying) {
        delete_copy(&entry.path);
    }
    if !jobs.is_empty() {
        let ids: Vec<u64> = jobs.iter().map(|job| job.id).collect();
        let spawned = thread::Builder::new()
            .name("muelle-shelf".into())
            .spawn(move || copy_all(jobs));
        if let Err(error) = spawned {
            muelle_shell::log::line(&format!("estantería: no se pudo copiar: {error}"));
            let mut state = state();
            state.entries.retain(|entry| !ids.contains(&entry.item.id));
            if source == Source::Dropped {
                state.skipped = Some(Skipped::Failed);
            }
        }
    }
    notify();
}

fn copy_all(jobs: Vec<Job>) {
    // SAFETY: This worker owns its COM apartment for the thumbnails and
    // balances it below, after every shell interface is released.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    for job in jobs {
        let copied = job
            .target
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::copy(&job.source, &job.target));
        if let Err(error) = &copied {
            muelle_shell::log::line(&format!(
                "estantería: no se pudo copiar `{}`: {error}",
                job.source.display()
            ));
        }
        let thumbnail = (copied.is_ok() && com.is_ok())
            .then(|| {
                muelle_shell::icons::thumbnail(&job.target.to_string_lossy(), THUMBNAIL_PIXELS)
            })
            .flatten()
            .map(|image| Thumbnail(Arc::new(image)));
        let stale = {
            let mut state = state();
            let state = &mut *state;
            match state
                .entries
                .iter_mut()
                .find(|entry| entry.item.id == job.id)
            {
                Some(entry) if copied.is_ok() => {
                    entry.item.copying = false;
                    entry.item.thumbnail = thumbnail;
                    if entry.source != Source::Dropped {
                        state.arrival = Some(Arrival {
                            serial: state.next_arrival,
                            at: Instant::now(),
                            source: entry.source,
                            name: entry.item.name.clone(),
                            thumbnail: entry.item.thumbnail.clone(),
                        });
                        state.next_arrival += 1;
                    }
                    false
                }
                Some(entry) => {
                    // Only a drop tells why: the rest is in the log above.
                    let dropped = entry.source == Source::Dropped;
                    state.entries.retain(|entry| entry.item.id != job.id);
                    if dropped {
                        state.skipped = Some(Skipped::Failed);
                    }
                    true
                }
                // Removed, or the shelf emptied, while it was being copied.
                None => true,
            }
        };
        if stale {
            delete_copy(&job.target);
        }
        notify();
    }
    if com.is_ok() {
        // SAFETY: Balances the successful initialization above.
        unsafe { CoUninitialize() };
    }
}

/// Deletes the folder holding the copy at `path`, only inside the shelf.
fn delete_copy(path: &Path) {
    let (Some(root), Some(folder)) = (root(), path.parent()) else {
        return;
    };
    if folder.parent() == Some(root.as_path()) {
        let _ = fs::remove_dir_all(folder);
    }
}

/// Takes the file with `id` off the shelf and deletes its copy. One still
/// being copied is deleted by the worker once the copy ends.
pub fn remove(id: u64) {
    let removed = {
        let mut state = state();
        let at = state.entries.iter().position(|entry| entry.item.id == id);
        let removed = at.map(|at| state.entries.remove(at));
        if removed.is_some() {
            state.skipped = None;
        }
        removed
    };
    if let Some(entry) = removed {
        if !entry.item.copying {
            delete_copy(&entry.path);
        }
        notify();
    }
}

/// Empties the shelf and deletes every copy.
pub fn clear() {
    let had = {
        let mut state = state();
        let had = !state.entries.is_empty() || state.skipped.is_some();
        state.entries.clear();
        state.skipped = None;
        state.arrival = None;
        had
    };
    reset();
    if had {
        notify();
    }
}

/// Deletes whatever copies are on disk: at startup, those left by a dock
/// that did not quit cleanly.
pub fn reset() {
    if let Some(root) = root() {
        let _ = fs::remove_dir_all(root);
    }
}

/// The copy of a file that is ready, to open or drag.
pub fn path(id: u64) -> Option<PathBuf> {
    state()
        .entries
        .iter()
        .find(|entry| entry.item.id == id && !entry.item.copying)
        .map(|entry| entry.path.clone())
}

/// Drags the copy of `id` into another app. Only a copy is offered, so the
/// file stays on the shelf. Runs a modal OLE loop: call it with no dock
/// state borrowed.
pub fn drag_out(id: u64) {
    let Some(path) = path(id) else {
        return;
    };
    DRAGGING.store(id, Ordering::Relaxed);
    if let Err(error) = muelle_shell::folder::drag_copy(&path.to_string_lossy()) {
        muelle_shell::log::line(&format!(
            "estantería: arrastrar `{}`: {error}",
            path.display()
        ));
    }
    DRAGGING.store(0, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    fn file(name: &str, bytes: u64) -> (String, Kind) {
        (name.to_owned(), Kind::File(bytes))
    }

    #[test]
    fn files_that_fit_are_kept_and_the_first_reason_for_leaving_one_out_is_told() {
        let (taken, skipped) = admit(
            vec![
                file("photo.jpg", 4 * MB),
                ("Folder".to_owned(), Kind::Folder),
                file("movie.mp4", MAX_FILE_BYTES + 1),
                file("notes.txt", 1),
            ],
            0,
            0,
        );
        assert_eq!(
            taken,
            [
                ("photo.jpg".to_owned(), 4 * MB),
                ("notes.txt".to_owned(), 1)
            ]
        );
        assert_eq!(skipped, Some(Skipped::Folder));

        let (taken, skipped) = admit(vec![file("exact.bin", MAX_FILE_BYTES)], 0, 0);
        assert_eq!(taken.len(), 1);
        assert_eq!(skipped, None);

        let (taken, skipped) = admit(vec![("gone.txt".to_owned(), Kind::Missing)], 0, 0);
        assert!(taken.is_empty());
        assert_eq!(skipped, Some(Skipped::Failed));
    }

    #[test]
    fn the_shelf_stops_at_its_item_and_total_size_limits() {
        let (taken, skipped) = admit(
            vec![file("one.txt", 1), file("two.txt", 1)],
            MAX_ITEMS - 1,
            0,
        );
        assert_eq!(taken, [("one.txt".to_owned(), 1)]);
        assert_eq!(skipped, Some(Skipped::Full));

        let almost = MAX_TOTAL_BYTES - 10 * MB;
        let (taken, skipped) = admit(
            vec![file("big.zip", 20 * MB), file("small.png", 5 * MB)],
            3,
            almost,
        );
        assert_eq!(taken, [("small.png".to_owned(), 5 * MB)]);
        assert_eq!(skipped, Some(Skipped::Full));

        let (taken, skipped) = admit(vec![file("huge.iso", u64::MAX)], 0, u64::MAX - 1);
        assert!(taken.is_empty());
        assert_eq!(skipped, Some(Skipped::TooLarge));
    }

    #[test]
    fn a_full_shelf_drops_its_oldest_automatic_image_and_never_a_dropped_file() {
        let held = |id, bytes, yields| Held { id, bytes, yields };
        let one = |size| std::iter::once(size);
        // Room left: nothing goes.
        assert!(displaced(vec![held(1, 1, true)], one(1)).is_empty());
        // Full: the oldest that came by itself, past the user's own.
        let mut full: Vec<Held> = (1..=MAX_ITEMS as u64)
            .map(|id| held(id, 1, id > 2))
            .collect();
        assert_eq!(displaced(full.clone(), one(1)), [3]);
        assert_eq!(displaced(full.clone(), [1, 1].into_iter()), [3, 4]);
        // Too large to keep anyway: nobody goes for it.
        assert!(displaced(full.clone(), one(MAX_FILE_BYTES + 1)).is_empty());
        // Only the user's files: the shelf says it is full, as before.
        for held in &mut full {
            held.yields = false;
        }
        assert!(displaced(full, one(1)).is_empty());
        // By size, only as many as needed; none when even all would not do.
        let heavy = vec![
            held(1, 500 * MB, true),
            held(2, 500 * MB, false),
            held(3, 500 * MB, true),
            held(4, 500 * MB, true),
        ];
        assert_eq!(displaced(heavy, one(400 * MB)), [1]);
        let stuck = vec![
            held(1, 10 * MB, true),
            held(2, 1000 * MB, false),
            held(3, 1000 * MB, false),
        ];
        assert!(displaced(stuck, one(400 * MB)).is_empty());
    }

    #[test]
    fn a_file_found_again_or_dragged_back_out_is_not_kept_twice() {
        let shelf = [("Captura 2026-12-30 101500.png", 120_000), ("cat.jpg", 9)];
        let on_shelf = || shelf.iter().map(|&(name, bytes)| (name, bytes));
        assert!(kept(on_shelf(), "Captura 2026-12-30 101500.png", 120_000));
        // Windows names are not case-sensitive.
        assert!(kept(on_shelf(), "CAT.JPG", 9));
        // Another file under the same name is a new one.
        assert!(!kept(on_shelf(), "cat.jpg", 10));
        assert!(!kept(on_shelf(), "dog.jpg", 9));
        assert!(!kept(std::iter::empty(), "cat.jpg", 9));
    }

    #[test]
    fn thumbnails_compare_by_identity_not_by_pixels() {
        let image = IconImage {
            width: 1,
            height: 1,
            bgra: vec![0, 0, 0, 255],
        };
        let one = Thumbnail(Arc::new(image.clone()));
        assert_eq!(one, one.clone());
        assert_ne!(one, Thumbnail(Arc::new(image)));
    }
}
