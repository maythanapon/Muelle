//! The folders that feed the shelf by themselves: new captures in the
//! screenshots folder and new images saved in Downloads.
//!
//! One worker thread waits on both folders with `ReadDirectoryChangesW` and
//! on an event that stops it, so it does nothing while nothing changes. A
//! file goes to the shelf once nothing has written to it for a moment and it
//! opens without sharing: browsers download under a temporary name and
//! rename the file when it is done, Snipping Tool writes it in place.
//!
//! Only files that appear (created, moved in or renamed to an image name)
//! count; one already there that is edited does not. Folders inside the
//! followed ones are not followed.

use std::{
    fs::{self, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Storage::FileSystem::{
            CreateFileW, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_REMOVED,
            FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_FILE_NAME,
            FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
        },
        System::{
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Threading::{CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects},
        },
    },
    core::HSTRING,
};

use crate::shelf::{self, Source};

/// How long a new file must go unwritten before it is taken.
const QUIET: Duration = Duration::from_millis(700);
/// A file still empty or held open this long after it appeared is let go.
/// One a browser finishes later comes back with its final rename.
const GIVE_UP: Duration = Duration::from_secs(60);
/// The changes one read can return before Windows drops them all.
const BUFFER_BYTES: usize = 16 * 1024;
/// Opening a file another process writes without sharing fails with this.
const SHARING_VIOLATION: i32 = 32;
/// What an image is called. Captures are PNG or JPEG; downloads anything a
/// browser shows.
const IMAGES: [&str; 12] = [
    "png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp", "avif", "heic", "heif", "tif", "tiff",
];

/// Follows the chosen folders until dropped.
pub struct Watch {
    /// Which folders: captures, downloads.
    folders: (bool, bool),
    stop: Arc<Stop>,
}

/// Tells the worker to end. Nobody waits for it: a folder on a slow network
/// drive can hold it for long, and the UI thread stops it.
struct Stop {
    /// Wakes the worker.
    event: HANDLE,
    /// From here on nothing it finds is kept.
    stopped: AtomicBool,
}

// SAFETY: Event handles can be signalled and waited on from any thread, and
// this one is closed only when neither side holds it.
unsafe impl Send for Stop {}
// SAFETY: As above.
unsafe impl Sync for Stop {}

impl Drop for Stop {
    fn drop(&mut self) {
        // SAFETY: Our own event; the last holder closes it.
        unsafe {
            let _ = CloseHandle(self.event);
        }
    }
}

impl Watch {
    /// Starts following the screenshots folder, Downloads, or both; `None`
    /// with neither, or when the worker cannot start.
    pub fn start(screenshots: bool, downloads: bool) -> Option<Self> {
        if !screenshots && !downloads {
            return None;
        }
        // SAFETY: An unnamed manual-reset event, closed by `Stop`.
        let event = unsafe { CreateEventW(None, true, false, None) }
            .inspect_err(|error| log(&format!("evento: {error}")))
            .ok()?;
        let stop = Arc::new(Stop {
            event,
            stopped: AtomicBool::new(false),
        });
        let worker = stop.clone();
        thread::Builder::new()
            .name("muelle-shelf-watch".into())
            .spawn(move || run(&worker, screenshots, downloads))
            .inspect_err(|error| log(&format!("no se pudo empezar: {error}")))
            .ok()?;
        Some(Self {
            folders: (screenshots, downloads),
            stop,
        })
    }

    /// The folders it follows: captures, downloads.
    pub fn folders(&self) -> (bool, bool) {
        self.folders
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.stopped.store(true, Ordering::Release);
        // SAFETY: Our own event, open while `stop` is held.
        unsafe {
            let _ = SetEvent(self.stop.event);
        }
    }
}

fn log(message: &str) {
    muelle_shell::log::line(&format!("estantería automática: {message}"));
}

/// Whether `name` is an image by its extension.
fn is_image(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            IMAGES
                .iter()
                .any(|image| image.eq_ignore_ascii_case(extension))
        })
}

/// What happened to a file in a followed folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    /// Created, moved in, or renamed to this name.
    Appeared,
    Written,
    /// Deleted, moved out, or renamed from this name.
    Gone,
}

impl Change {
    fn from_action(action: u32) -> Option<Self> {
        match action {
            a if a == FILE_ACTION_ADDED.0 || a == FILE_ACTION_RENAMED_NEW_NAME.0 => {
                Some(Self::Appeared)
            }
            a if a == FILE_ACTION_MODIFIED.0 => Some(Self::Written),
            a if a == FILE_ACTION_REMOVED.0 || a == FILE_ACTION_RENAMED_OLD_NAME.0 => {
                Some(Self::Gone)
            }
            _ => None,
        }
    }
}

/// The actions and names in a list of `FILE_NOTIFY_INFORMATION` records.
/// Stops at a record that does not fit.
fn records(buffer: &[u8]) -> Vec<(u32, String)> {
    let word = |at: usize| -> Option<u32> {
        buffer
            .get(at..at + 4)
            .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    let mut found = Vec::new();
    let mut at = 0usize;
    while let (Some(next), Some(action), Some(length)) = (word(at), word(at + 4), word(at + 8)) {
        let start = at + 12;
        let Some(name) = buffer.get(start..start + length as usize) else {
            break;
        };
        let units: Vec<u16> = name
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect();
        found.push((action, String::from_utf16_lossy(&units)));
        if next == 0 {
            break;
        }
        at += next as usize;
    }
    found
}

/// A file that appeared and is waited on.
#[derive(Debug)]
struct Pending {
    path: PathBuf,
    source: Source,
    appeared: Instant,
    /// Last written, or last found not ready.
    touched: Instant,
}

/// The new images being waited on until nothing writes to them.
#[derive(Debug, Default)]
struct Waiting {
    files: Vec<Pending>,
}

impl Waiting {
    fn change(&mut self, path: PathBuf, source: Source, change: Change, now: Instant) {
        let at = self.files.iter().position(|file| file.path == path);
        match (change, at) {
            (Change::Gone, Some(at)) => {
                self.files.remove(at);
            }
            (Change::Appeared | Change::Written, Some(at)) => self.files[at].touched = now,
            (Change::Appeared, None) => {
                let image = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(is_image);
                if image {
                    self.files.push(Pending {
                        path,
                        source,
                        appeared: now,
                        touched: now,
                    });
                }
            }
            (Change::Written | Change::Gone, None) => {}
        }
    }

    /// How long until the next file has been quiet long enough.
    fn wait(&self, now: Instant) -> Option<Duration> {
        self.files
            .iter()
            .map(|file| (file.touched + QUIET).saturating_duration_since(now))
            .min()
    }

    /// Takes the files that have been quiet long enough.
    fn quiet(&mut self, now: Instant) -> Vec<Pending> {
        let (quiet, busy) = std::mem::take(&mut self.files)
            .into_iter()
            .partition(|file| now.saturating_duration_since(file.touched) >= QUIET);
        self.files = busy;
        quiet
    }

    /// Waits on a file found not ready yet, unless it has been too long.
    fn retry(&mut self, mut file: Pending, now: Instant) {
        if now.saturating_duration_since(file.appeared) < GIVE_UP {
            file.touched = now;
            self.files.push(file);
        }
    }
}

/// Whether a quiet file can be copied now.
#[derive(Debug, PartialEq, Eq)]
enum Ready {
    Yes,
    /// Empty, or still held open by whoever writes it.
    NotYet,
    /// Gone, a folder, or unreadable.
    Never,
}

fn ready(path: &Path) -> Ready {
    match fs::metadata(path) {
        Ok(meta) if !meta.is_file() => return Ready::Never,
        Ok(meta) if meta.len() == 0 => return Ready::NotYet,
        Ok(_) => {}
        Err(_) => return Ready::Never,
    }
    match OpenOptions::new().read(true).share_mode(0).open(path) {
        Ok(_) => Ready::Yes,
        Err(error) if error.raw_os_error() == Some(SHARING_VIOLATION) => Ready::NotYet,
        Err(error) => {
            log(&format!("abrir `{}`: {error}", path.display()));
            Ready::Never
        }
    }
}

/// A followed folder and the read pending on it.
struct Folder {
    path: PathBuf,
    source: Source,
    handle: HANDLE,
    /// Signalled when the read ends; owned by `overlapped`.
    event: HANDLE,
    overlapped: OVERLAPPED,
    /// `u32`s, as Windows wants the records aligned.
    buffer: Vec<u32>,
    /// A read is pending: Windows may still write to `buffer`.
    reading: bool,
}

impl Folder {
    fn open(path: String, source: Source) -> Option<Box<Self>> {
        // SAFETY: The handle is closed in `drop`; overlapped reads only.
        let handle = unsafe {
            CreateFileW(
                &HSTRING::from(path.as_str()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .inspect_err(|error| log(&format!("abrir la carpeta `{path}`: {error}")))
        .ok()?;
        // SAFETY: An unnamed manual-reset event, closed in `drop`.
        let event = match unsafe { CreateEventW(None, true, false, None) } {
            Ok(event) => event,
            Err(error) => {
                log(&format!("evento de `{path}`: {error}"));
                // SAFETY: Opened above.
                unsafe {
                    let _ = CloseHandle(handle);
                }
                return None;
            }
        };
        let mut folder = Box::new(Self {
            path: PathBuf::from(path),
            source,
            handle,
            event,
            overlapped: OVERLAPPED {
                hEvent: event,
                ..Default::default()
            },
            buffer: vec![0; BUFFER_BYTES / 4],
            reading: false,
        });
        folder.read().then_some(folder)
    }

    /// Asks for the next changes; the event is signalled when they come.
    fn read(&mut self) -> bool {
        self.overlapped = OVERLAPPED {
            hEvent: self.event,
            ..Default::default()
        };
        // SAFETY: Our own event, waited on by this thread only.
        unsafe {
            let _ = ResetEvent(self.event);
        }
        // SAFETY: The buffer and `overlapped` live in this box, which is not
        // freed before the read ends or is cancelled (see `drop`).
        let asked = unsafe {
            ReadDirectoryChangesW(
                self.handle,
                self.buffer.as_mut_ptr().cast(),
                BUFFER_BYTES as u32,
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_SIZE
                    | FILE_NOTIFY_CHANGE_LAST_WRITE,
                None,
                Some(&raw mut self.overlapped),
                None,
            )
        };
        self.reading = asked
            .inspect_err(|error| log(&format!("seguir `{}`: {error}", self.path.display())))
            .is_ok();
        self.reading
    }

    /// The changes of the read that ended. Too many at once come as none.
    fn changes(&mut self) -> Vec<(PathBuf, Change)> {
        let mut bytes = 0u32;
        // SAFETY: The read on this handle and `overlapped` has ended.
        let ended =
            unsafe { GetOverlappedResult(self.handle, &self.overlapped, &mut bytes, false) };
        self.reading = false;
        if ended.is_err() {
            return Vec::new();
        }
        let len = (bytes as usize).min(BUFFER_BYTES);
        // SAFETY: The buffer is `BUFFER_BYTES` long and Windows wrote `len`.
        let buffer = unsafe { std::slice::from_raw_parts(self.buffer.as_ptr().cast::<u8>(), len) };
        records(buffer)
            .into_iter()
            .filter_map(|(action, name)| {
                Change::from_action(action).map(|change| (self.path.join(name), change))
            })
            .collect()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let mut bytes = 0u32;
        // SAFETY: Cancels our own read and waits for Windows to let go of the
        // buffer before it is freed (with none pending there is nothing to
        // wait for, and waiting would never end), then closes our handles.
        unsafe {
            if self.reading {
                let _ = CancelIoEx(self.handle, Some(&self.overlapped));
                let _ = GetOverlappedResult(self.handle, &self.overlapped, &mut bytes, true);
            }
            let _ = CloseHandle(self.handle);
            let _ = CloseHandle(self.event);
        }
    }
}

fn run(stop: &Stop, screenshots: bool, downloads: bool) {
    let mut folders: Vec<Box<Folder>> = Vec::new();
    if screenshots {
        match muelle_shell::system::screenshots_folder() {
            Some(path) => folders.extend(Folder::open(path, Source::Screenshot)),
            None => log("no se encontró la carpeta de capturas"),
        }
    }
    if downloads {
        match muelle_shell::system::downloads_folder() {
            // The same folder twice would add each file twice.
            Some(path) if folders.iter().any(|folder| folder.path == Path::new(&path)) => {}
            Some(path) => folders.extend(Folder::open(path, Source::Download)),
            None => log("no se encontró la carpeta Descargas"),
        }
    }
    if folders.is_empty() {
        return;
    }
    let mut waiting = Waiting::default();
    loop {
        let handles: Vec<HANDLE> = std::iter::once(stop.event)
            .chain(folders.iter().map(|folder| folder.event))
            .collect();
        let timeout = waiting.wait(Instant::now()).map_or(INFINITE, |wait| {
            u32::try_from(wait.as_millis()).unwrap_or(u32::MAX).max(1)
        });
        // SAFETY: Live handles: ours and the folders' events.
        let woke = unsafe { WaitForMultipleObjects(&handles, false, timeout) };
        if woke == WAIT_OBJECT_0 {
            return;
        }
        let now = Instant::now();
        if woke != WAIT_TIMEOUT {
            let index = woke.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
            let Some(folder) = index.checked_sub(1).and_then(|at| folders.get_mut(at)) else {
                // A failed wait: stop rather than spin.
                log(&format!("esperar: {woke:?}"));
                return;
            };
            for (path, change) in folder.changes() {
                waiting.change(path, folder.source, change, now);
            }
            if !folder.read() {
                folders.remove(index - 1);
                if folders.is_empty() {
                    return;
                }
            }
        }
        for file in waiting.quiet(now) {
            match ready(&file.path) {
                Ready::Yes => shelf::add_found(&file.path, file.source, &stop.stopped),
                Ready::NotYet => waiting.retry(file, now),
                Ready::Never => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(next: u32, action: u32, name: &str) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut bytes = Vec::new();
        bytes.extend(next.to_le_bytes());
        bytes.extend(action.to_le_bytes());
        bytes.extend(((units.len() * 2) as u32).to_le_bytes());
        for unit in units {
            bytes.extend(unit.to_le_bytes());
        }
        // Records start on a four-byte boundary.
        while bytes.len() % 4 != 0 {
            bytes.push(0);
        }
        bytes
    }

    #[test]
    fn only_images_count_whatever_the_case_of_their_extension() {
        for name in [
            "Captura 2026-12-30.png",
            "photo.JPG",
            "meme.webp",
            "scan.Tiff",
        ] {
            assert!(is_image(name), "{name}");
        }
        for name in [
            "Unconfirmed 123.crdownload",
            "photo.jpg.part",
            "report.pdf",
            "png",
            "notes.txt",
            "",
        ] {
            assert!(!is_image(name), "{name}");
        }
    }

    #[test]
    fn the_change_list_windows_writes_is_read_record_by_record() {
        let mut buffer = record(
            0,
            FILE_ACTION_RENAMED_OLD_NAME.0,
            "Unconfirmed 1.crdownload",
        );
        let next = buffer.len() as u32;
        buffer[..4].copy_from_slice(&next.to_le_bytes());
        buffer.extend(record(0, FILE_ACTION_RENAMED_NEW_NAME.0, "foto ñ.jpg"));
        assert_eq!(
            records(&buffer),
            [
                (
                    FILE_ACTION_RENAMED_OLD_NAME.0,
                    "Unconfirmed 1.crdownload".to_owned()
                ),
                (FILE_ACTION_RENAMED_NEW_NAME.0, "foto ñ.jpg".to_owned()),
            ]
        );
        // A record cut short is left out, and nothing past it is read.
        let cut = &buffer[..buffer.len() - 4];
        assert_eq!(records(cut).len(), 1);
        assert!(records(&[]).is_empty());
    }

    #[test]
    fn a_new_image_is_taken_once_nothing_writes_to_it() {
        let start = Instant::now();
        let mut waiting = Waiting::default();
        let photo = PathBuf::from(r"C:\Downloads\photo.jpg");
        waiting.change(photo.clone(), Source::Download, Change::Appeared, start);
        // Not an image: never waited on.
        waiting.change(
            PathBuf::from(r"C:\Downloads\photo.jpg.crdownload"),
            Source::Download,
            Change::Appeared,
            start,
        );
        assert_eq!(waiting.wait(start), Some(QUIET));

        // Still being written: the wait starts again.
        let later = start + QUIET / 2;
        waiting.change(photo.clone(), Source::Download, Change::Written, later);
        assert!(waiting.quiet(start + QUIET).is_empty());
        assert_eq!(waiting.wait(start + QUIET), Some(QUIET / 2));

        let taken = waiting.quiet(later + QUIET);
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].path, photo);
        assert_eq!(taken[0].source, Source::Download);
        assert_eq!(waiting.wait(later + QUIET), None);
    }

    #[test]
    fn edits_to_old_files_and_files_that_go_away_are_left_alone() {
        let start = Instant::now();
        let mut waiting = Waiting::default();
        let old = PathBuf::from(r"C:\Pictures\Screenshots\old.png");
        waiting.change(old, Source::Screenshot, Change::Written, start);
        assert_eq!(waiting.wait(start), None);

        // Firefox's empty placeholder, deleted before the finished download
        // is renamed over it.
        let photo = PathBuf::from(r"C:\Downloads\cat.png");
        waiting.change(photo.clone(), Source::Download, Change::Appeared, start);
        waiting.change(photo, Source::Download, Change::Gone, start);
        assert!(waiting.quiet(start + QUIET).is_empty());
    }

    #[test]
    fn a_file_not_ready_is_waited_on_for_a_while_then_let_go() {
        let start = Instant::now();
        let mut waiting = Waiting::default();
        let photo = PathBuf::from(r"C:\Downloads\big.png");
        waiting.change(photo, Source::Download, Change::Appeared, start);
        let file = waiting.quiet(start + QUIET).remove(0);
        waiting.retry(file, start + QUIET);
        assert_eq!(waiting.wait(start + QUIET), Some(QUIET));

        let file = waiting.quiet(start + GIVE_UP).remove(0);
        waiting.retry(file, start + GIVE_UP);
        assert_eq!(waiting.wait(start + GIVE_UP), None);
    }

    #[test]
    fn an_empty_or_missing_file_is_not_taken() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("muelle-shelf-watch-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let empty = dir.join("empty.png");
        let full = dir.join("full.png");
        fs::write(&empty, [])?;
        fs::write(&full, [1, 2, 3])?;
        assert_eq!(ready(&empty), Ready::NotYet);
        assert_eq!(ready(&full), Ready::Yes);
        assert_eq!(ready(&dir.join("missing.png")), Ready::Never);
        assert_eq!(ready(&dir), Ready::Never);
        {
            // Held open by whoever writes it.
            let _writer = OpenOptions::new().write(true).share_mode(0).open(&full)?;
            assert_eq!(ready(&full), Ready::NotYet);
        }
        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
