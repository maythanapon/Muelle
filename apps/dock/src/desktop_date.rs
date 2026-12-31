//! The day, the date and the time written on the desktop: a window of its own
//! under every other one, right above the wallpaper. It is dragged where the
//! user wants it, wakes once a minute, and reads the wallpaper only when that
//! or its place changes. The app keeps it (`app/desktop_date.rs`).

use std::{
    cell::Cell,
    path::PathBuf,
    sync::{Mutex, PoisonError},
    time::SystemTime,
};

use anyhow::Result;
use muelle_config::{DATE_PLACE_STEPS, DateAlign, DateFont, DesktopDate, DesktopDatePlace};
use muelle_shell::{
    desktop_date::{self as date, Sample, Words, words},
    system::{self, Monitor},
    tracker,
};
use windows::{
    UI::{
        Color,
        Composition::{ContainerVisual, Desktop::DesktopWindowTarget, SpriteVisual},
    },
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::ClientToScreen,
        System::{LibraryLoader::GetModuleHandleW, WinRT::Composition::ICompositorDesktopInterop},
        UI::{
            Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GW_HWNDNEXT, GetTopWindow,
                GetWindow, GetWindowRect, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST,
                IDC_ARROW, IDC_SIZEALL, IsIconic, IsWindowVisible, LoadCursorW, MA_NOACTIVATE,
                PostMessageW, RegisterClassW, SPI_SETDESKWALLPAPER, SWP_NOACTIVATE, SWP_NOMOVE,
                SWP_NOREDRAW, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetCursor, SetTimer,
                SetWindowPos, WM_APP, WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_DPICHANGED,
                WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
                WM_POWERBROADCAST, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMECHANGE, WM_TIMER,
                WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
                WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
    core::{Interface, w},
};
use windows_numerics::{Vector2, Vector3};

use crate::{
    gfx::{
        Gfx,
        caption::{Edge, Line, Typeface},
    },
    weather::close_tree,
};

const TICK: usize = 1;
const SAMPLED: u32 = WM_APP + 1;
/// How far the pointer goes before a press is a drag, in pixels.
const DRAG_FROM: i32 = 4;
/// How near the middle of the display it lets itself be centred.
const SNAP: i32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Another minute, a new time zone, or back from sleep.
    Tick,
    /// Displays or regional formats changed.
    Settings,
    Wallpaper,
    /// The wallpaper was read.
    Sampled,
    Moved,
    Menu,
}

/// A drag under way: where the pointer and the window were.
#[derive(Clone, Copy)]
struct Drag {
    pointer: POINT,
    window: RECT,
    moving: bool,
}

thread_local! {
    static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
}
/// What a worker read of the wallpaper, until the window's thread takes it.
static READ: Mutex<Option<Sample>> = Mutex::new(None);

pub struct Widget {
    pub hwnd: HWND,
    target: DesktopWindowTarget,
    root: ContainerVisual,
    text: SpriteVisual,
    display: Typeface,
    plain: Typeface,
    /// The user's font and the file it came from; `None` if it is not one.
    own: Option<(String, Option<Typeface>)>,
    sample: Option<Sample>,
    /// The wallpaper Windows showed when it was last read.
    wallpaper: Option<SystemTime>,
    drawn: Option<Drawn>,
    /// Empty room around the text, in pixels.
    margin: i32,
    size: (i32, i32),
    locked: bool,
}

/// All that a picture of the text depends on.
#[derive(Clone, PartialEq)]
struct Drawn {
    words: Words,
    settings: DesktopDate,
    ink: [u8; 3],
    scale: f32,
    width: i32,
}

impl Widget {
    /// Not shown yet.
    pub fn new(gfx: &Gfx, locked: bool) -> Result<Self> {
        let display = gfx.typeface(date::font::DISPLAY)?;
        let plain = gfx.typeface(date::font::TEXT)?;
        let hwnd = create_window(locked)?;
        let built = (|| {
            let c = &gfx.compositor;
            // SAFETY: `hwnd` is the live window created above.
            let target = unsafe {
                c.cast::<ICompositorDesktopInterop>()?
                    .CreateDesktopWindowTarget(hwnd, false)?
            };
            let root = c.CreateContainerVisual()?;
            let text = c.CreateSpriteVisual()?;
            root.Children()?.InsertAtTop(&text)?;
            target.SetRoot(&root)?;
            anyhow::Ok((target, root, text))
        })();
        let (target, root, text) = match built {
            Ok(built) => built,
            Err(error) => {
                // SAFETY: Our own window, which nothing holds yet.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return Err(error);
            }
        };
        Ok(Self {
            hwnd,
            target,
            root,
            text,
            display,
            plain,
            own: None,
            sample: None,
            wallpaper: None,
            drawn: None,
            margin: 0,
            size: (0, 0),
            locked,
        })
    }

    /// Whether it was made for the same way of taking clicks.
    pub fn serves(&self, settings: &DesktopDate) -> bool {
        self.locked == settings.locked
    }

    /// Draws what changed, puts it at `place` on `monitor`, and wakes at the
    /// next minute.
    pub fn show(
        &mut self,
        gfx: &Gfx,
        settings: &DesktopDate,
        place: &DesktopDatePlace,
        monitor: &Monitor,
        scale: f32,
    ) -> Result<()> {
        self.draw(gfx, settings, monitor, scale)?;
        if !dragging() {
            let (x, y) = corner(
                place,
                settings.align,
                monitor.screen,
                self.size,
                self.margin,
            );
            let mut current = RECT::default();
            // SAFETY: Read-only query on our own live window.
            let same_rect = unsafe { GetWindowRect(self.hwnd, &mut current) }.is_ok()
                && current.left == x
                && current.top == y
                && current.right - current.left == self.size.0
                && current.bottom - current.top == self.size.1;
            if !same_rect {
                // SAFETY: Our own window; no activation and no change of order.
                unsafe {
                    SetWindowPos(
                        self.hwnd,
                        None,
                        x,
                        y,
                        self.size.0,
                        self.size.1,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    )?;
                }
            }
        }
        self.settle();
        // SAFETY: Our own window, on its thread; the same id replaces it.
        unsafe { SetTimer(Some(self.hwnd), TICK, crate::app::minute_now().1, None) };
        Ok(())
    }

    fn draw(
        &mut self,
        gfx: &Gfx,
        settings: &DesktopDate,
        monitor: &Monitor,
        scale: f32,
    ) -> Result<()> {
        let wanted = Drawn {
            words: words(settings),
            settings: settings.clone(),
            ink: date::choose(settings, self.sample),
            scale,
            width: monitor.screen.right - monitor.screen.left,
        };
        if self.drawn.as_ref() == Some(&wanted) {
            return Ok(());
        }
        self.load_own_font(gfx, settings);
        let day = match settings.font {
            DateFont::Futuristic => &self.display,
            DateFont::Modern => &self.plain,
            DateFont::File => self
                .own
                .as_ref()
                .and_then(|(_, face)| face.as_ref())
                .unwrap_or(&self.display),
        };
        // A word half in another font looks broken: Russian, or Turkish's "İ".
        let day = if day.covers(&wanted.words.day) {
            day
        } else {
            &self.plain
        };
        let unit = scale * settings.size as f32 / 100.0;
        let edge = match settings.align {
            DateAlign::Left => Edge::Left,
            DateAlign::Center => Edge::Center,
            DateAlign::Right => Edge::Right,
        };
        let [r, g, b] = wanted.ink;
        let ink = Color {
            A: (settings.opacity * 255 / 100).min(255) as u8,
            R: r,
            G: g,
            B: b,
        };
        // Drawn again, smaller, if a long day does not fit the display.
        let mut unit = unit;
        let room = wanted.width as f32 * 0.94;
        let mut attempt = 0;
        let (image, margin) = loop {
            // Capitals of 44, then 13, with the gaps of a printed heading.
            let (big, small) = (44.0 * unit, 13.0 * unit);
            let margin = (24.0 * unit).ceil();
            let mut lines = vec![Line {
                text: &wanted.words.day,
                face: day,
                cap: big,
                tracking: big * settings.spacing as f32 / 100.0,
                baseline: big,
            }];
            for (text, gap) in [(&wanted.words.date, 28.0), (&wanted.words.time, 30.0)] {
                if !text.is_empty() {
                    lines.push(Line {
                        text,
                        face: &self.plain,
                        cap: small,
                        tracking: small * 0.12,
                        baseline: small + gap * if lines.len() == 1 { 1.2 } else { 0.72 } * unit,
                    });
                }
            }
            let image = gfx.caption_brush(&lines, edge, ink, margin)?;
            let width = image.width - 2.0 * margin;
            if width <= room || attempt == 2 {
                break (image, margin);
            }
            attempt += 1;
            unit *= room / width * 0.99;
        };
        let size = Vector2::new(image.width, image.height);
        self.text.SetBrush(&image.brush)?;
        self.text.SetSize(size)?;
        if settings.shadow {
            let light = date::is_light(wanted.ink);
            let shadow = gfx.compositor.CreateDropShadow()?;
            shadow.SetMask(&image.brush)?;
            shadow.SetBlurRadius(10.0 * unit)?;
            shadow.SetOffset(Vector3::new(0.0, if light { 1.5 * unit } else { 0.0 }, 0.0))?;
            shadow.SetColor(Color {
                A: if light { 150 } else { 110 },
                R: if light { 0 } else { 255 },
                G: if light { 0 } else { 255 },
                B: if light { 0 } else { 255 },
            })?;
            self.text.SetShadow(&shadow)?;
        } else {
            self.text.SetShadow(None)?;
        }
        self.root.SetSize(size)?;
        self.margin = margin as i32;
        self.size = (image.width as i32, image.height as i32);
        self.drawn = Some(wanted);
        Ok(())
    }

    fn load_own_font(&mut self, gfx: &Gfx, settings: &DesktopDate) {
        let Some(file) = settings
            .font_file
            .as_ref()
            .filter(|_| settings.font == DateFont::File)
        else {
            self.own = None;
            return;
        };
        if self.own.as_ref().is_some_and(|(from, _)| from == file) {
            return;
        }
        let face = date::font::read(std::path::Path::new(file))
            .map_err(|problem| anyhow::anyhow!("{}", problem.code()))
            .and_then(|(bytes, _)| gfx.typeface(&bytes))
            .inspect_err(|error| {
                muelle_shell::log::line(&format!("fuente de la fecha del escritorio: {error:#}"));
            });
        self.own = Some((file.clone(), face.ok()));
    }

    /// Keeps the widget visible right above the highest visible desktop layer
    /// (`Progman` or a raised `WorkerW`) and beneath every open app window above
    /// it. Never pushes the widget to `HWND_BOTTOM` blindly (which buries it
    /// behind a raised `WorkerW`) and skips `SetWindowPos` when already settled
    /// to avoid flicker (#448).
    pub fn settle(&self) {
        let entries = snapshot_z_order(self.hwnd);
        let action = plan_z_order(&entries, self.hwnd.0 as isize);
        if !apply_z_action(self.hwnd, action) {
            // If the anchor window closed mid-call, recompute once.
            let retry = snapshot_z_order(self.hwnd);
            let _ = apply_z_action(self.hwnd, plan_z_order(&retry, self.hwnd.0 as isize));
        }
    }

    #[cfg(test)]
    fn above_desktop(&self) -> bool {
        let mut below = self.hwnd;
        // SAFETY: Read-only walk; ends at the last window or a stale one.
        unsafe {
            for _ in 0..2_000 {
                let Ok(next) = GetWindow(below, GW_HWNDNEXT) else {
                    return false;
                };
                if next.is_invalid() {
                    return false;
                }
                below = next;
                if IsWindowVisible(below).as_bool() && is_desktop_layer(below) {
                    return IsWindowVisible(self.hwnd).as_bool();
                }
            }
        }
        false
    }

    /// Whether Windows shows another picture than the one last read, as its
    /// slideshow does without telling.
    pub fn wallpaper_changed(&mut self) -> bool {
        let now = wallpaper_stamp();
        now != std::mem::replace(&mut self.wallpaper, now)
    }

    /// Reads the wallpaper behind the text on a worker; `Event::Sampled`
    /// follows.
    pub fn read_wallpaper(&self, monitor: &Monitor) {
        let (hwnd, screen) = (self.hwnd.0 as isize, monitor.screen);
        let (margin, mut rect) = (self.margin, RECT::default());
        // SAFETY: Our own live window.
        if unsafe { GetWindowRect(self.hwnd, &mut rect) }.is_err() {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("muelle-date".into())
            .spawn(move || {
                let (width, height) = (
                    (screen.right - screen.left).max(1) as f32,
                    (screen.bottom - screen.top).max(1) as f32,
                );
                let area = [
                    (rect.left + margin - screen.left) as f32 / width,
                    (rect.top + margin - screen.top) as f32 / height,
                    (rect.right - margin - screen.left) as f32 / width,
                    (rect.bottom - margin - screen.top) as f32 / height,
                ];
                let sample = date::sample(hwnd, width / height, area);
                *READ.lock().unwrap_or_else(PoisonError::into_inner) = Some(sample);
                // SAFETY: A message without data; fails if the window is gone.
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), SAMPLED, WPARAM(0), LPARAM(0));
                }
            });
        if let Err(error) = spawned {
            muelle_shell::log::line(&format!("color de la fecha del escritorio: {error}"));
        }
    }

    pub fn take_sample(&mut self) {
        let read = READ.lock().unwrap_or_else(PoisonError::into_inner).take();
        self.sample = read.or(self.sample);
    }

    /// Where the user left it, on the display under its middle.
    pub fn dropped(&self, align: DateAlign) -> Option<(DesktopDatePlace, Monitor)> {
        let mut rect = RECT::default();
        // SAFETY: Our own live window.
        unsafe { GetWindowRect(self.hwnd, &mut rect) }.ok()?;
        let middle = POINT {
            x: (rect.left + rect.right) / 2,
            y: (rect.top + rect.bottom) / 2,
        };
        let monitor = system::monitor_at(middle).or_else(system::primary_monitor)?;
        let mut place = place_of(rect, align, monitor.screen, self.margin);
        place.monitor = system::displays::connected()
            .into_iter()
            .find(|display| display.monitor.screen == monitor.screen && !display.primary)
            .map(|display| display.id);
        Some((place, monitor))
    }
}

impl Drop for Widget {
    fn drop(&mut self) {
        DRAG.set(None);
        let _ = self.target.SetRoot(None);
        close_tree(&self.root);
        let _ = self.target.Close();
        // SAFETY: Our own window, destroyed once; its timer goes with it.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// The window's corner so that the text's edge, or its middle, is at `place`,
/// all of it on `screen`.
fn corner(
    place: &DesktopDatePlace,
    align: DateAlign,
    screen: RECT,
    size: (i32, i32),
    margin: i32,
) -> (i32, i32) {
    let along = |from: i32, to: i32, part: u32| {
        from + (i64::from(to - from) * i64::from(part) / i64::from(DATE_PLACE_STEPS)) as i32
    };
    let at = along(screen.left, screen.right, place.x);
    let x = match align {
        DateAlign::Left => at - margin,
        DateAlign::Center => at - size.0 / 2,
        DateAlign::Right => at - size.0 + margin,
    };
    let y = along(screen.top, screen.bottom, place.y) - margin;
    fit((x, y), screen, size, margin)
}

/// Keeps the text on the display; its empty margin may go past the edge.
fn fit((x, y): (i32, i32), screen: RECT, size: (i32, i32), margin: i32) -> (i32, i32) {
    let within = |at: i32, from: i32, to: i32, size: i32| {
        let first = from - margin;
        at.clamp(first, (to - size + margin).max(first))
    };
    (
        within(x, screen.left, screen.right, size.0),
        within(y, screen.top, screen.bottom, size.1),
    )
}

fn place_of(rect: RECT, align: DateAlign, screen: RECT, margin: i32) -> DesktopDatePlace {
    let part = |at: i32, from: i32, to: i32| {
        let (at, span) = (i64::from(at - from), i64::from((to - from).max(1)));
        // Rounded, so that dropping it again where it was moves nothing.
        ((at * i64::from(DATE_PLACE_STEPS) + span / 2) / span).clamp(0, i64::from(DATE_PLACE_STEPS))
            as u32
    };
    let x = match align {
        DateAlign::Left => rect.left + margin,
        DateAlign::Center => (rect.left + rect.right) / 2,
        DateAlign::Right => rect.right - margin,
    };
    DesktopDatePlace {
        x: part(x, screen.left, screen.right),
        y: part(rect.top + margin, screen.top, screen.bottom),
        monitor: None,
    }
}

/// When Windows last put up a picture: it writes this copy each time.
fn wallpaper_stamp() -> Option<SystemTime> {
    PathBuf::from(std::env::var_os("APPDATA")?)
        .join(r"Microsoft\Windows\Themes\TranscodedWallpaper")
        .metadata()
        .and_then(|data| data.modified())
        .ok()
}

fn dragging() -> bool {
    DRAG.get().is_some_and(|drag| drag.moving)
}

fn create_window(locked: bool) -> Result<HWND> {
    let class = w!("MuelleDesktopDate");
    let mut style = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    if locked {
        style |= WS_EX_LAYERED | WS_EX_TRANSPARENT;
    }
    // SAFETY: Standard class registration and window creation on the UI
    // thread; the window is destroyed in `Drop`.
    unsafe {
        let instance = GetModuleHandleW(None)?;
        // Registering an existing class fails harmlessly.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(date_proc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        });
        Ok(CreateWindowExW(
            style,
            class,
            w!("Muelle"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?)
    }
}

/// The point of a mouse message, on the screen.
fn pointer(hwnd: HWND, l: LPARAM) -> POINT {
    let mut point = POINT {
        x: i32::from(l.0 as i16),
        y: i32::from((l.0 >> 16) as i16),
    };
    // SAFETY: Our own window and a valid point.
    unsafe {
        let _ = ClientToScreen(hwnd, &mut point);
    }
    point
}

fn press(hwnd: HWND, pointer: POINT) {
    let mut window = RECT::default();
    // SAFETY: Our own window, on its thread.
    unsafe {
        if GetWindowRect(hwnd, &mut window).is_err() {
            return;
        }
        SetCapture(hwnd);
    }
    DRAG.set(Some(Drag {
        pointer,
        window,
        moving: false,
    }));
}

fn follow(hwnd: HWND, mut drag: Drag, pointer: POINT) {
    let (dx, dy) = (pointer.x - drag.pointer.x, pointer.y - drag.pointer.y);
    if !drag.moving && dx.abs().max(dy.abs()) < DRAG_FROM {
        return;
    }
    drag.moving = true;
    DRAG.set(Some(drag));
    let (mut x, mut y) = (drag.window.left + dx, drag.window.top + dy);
    let size = (
        drag.window.right - drag.window.left,
        drag.window.bottom - drag.window.top,
    );
    if let Some(monitor) = system::monitor_at(pointer) {
        let screen = monitor.screen;
        let middle = (
            (screen.left + screen.right - size.0) / 2,
            (screen.top + screen.bottom - size.1) / 2,
        );
        if (x - middle.0).abs() < SNAP {
            x = middle.0;
        }
        if (y - middle.1).abs() < SNAP {
            y = middle.1;
        }
    }
    // SAFETY: Moves only our own window, without activating it.
    unsafe {
        if let Ok(cursor) = LoadCursorW(None, IDC_SIZEALL) {
            SetCursor(Some(cursor));
        }
        let _ = SetWindowPos(
            hwnd,
            None,
            x,
            y,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE,
        );
    }
}

unsafe extern "system" fn date_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    const RESUMED: usize = 0x12;
    let event = match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONDOWN => {
            press(hwnd, pointer(hwnd, l));
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            if let Some(drag) = DRAG.get() {
                follow(hwnd, drag, pointer(hwnd, l));
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            // Releasing the capture comes back here with nothing left.
            let drag = DRAG.take();
            // SAFETY: Our own window, on its thread.
            unsafe {
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
            }
            if !drag.is_some_and(|drag| drag.moving) {
                return LRESULT(0);
            }
            Event::Moved
        }
        WM_RBUTTONUP => Event::Menu,
        WM_TIMER if w.0 == TICK => Event::Tick,
        WM_TIMECHANGE => Event::Tick,
        WM_POWERBROADCAST if w.0 == RESUMED => Event::Tick,
        SAMPLED => Event::Sampled,
        WM_SETTINGCHANGE if w.0 == SPI_SETDESKWALLPAPER.0 as usize => Event::Wallpaper,
        // The regional formats are announced by name, without a number.
        WM_SETTINGCHANGE if w.0 == 0 => Event::Settings,
        WM_DISPLAYCHANGE => Event::Settings,
        // It is drawn for the display it is put on, never resized by Windows.
        WM_DPICHANGED => return LRESULT(0),
        // SAFETY: Standard forwarding.
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    };
    crate::app::desktop_date_event(event);
    if msg == WM_POWERBROADCAST {
        return LRESULT(1);
    }
    LRESULT(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ZEntry {
    hwnd: isize,
    visible: bool,
    topmost: bool,
    desktop: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ZAction {
    Keep,
    After {
        anchor: isize,
        demote_first: bool,
        promote_first: bool,
        show: bool,
    },
    TopOfNonTopmost {
        demote_first: bool,
        show: bool,
    },
    TopOfTopmost {
        show: bool,
    },
    Bottom {
        show: bool,
    },
}

fn is_desktop_layer(hwnd: HWND) -> bool {
    if !tracker::is_wallpaper(hwnd) {
        return false;
    }
    let mut rect = RECT::default();
    // SAFETY: Read-only query on a top-level window.
    unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
        && rect.right > rect.left
        && rect.bottom > rect.top
}

fn snapshot_z_order(own: HWND) -> Vec<ZEntry> {
    let mut entries = Vec::with_capacity(32);
    // SAFETY: Read-only walk of top-level windows, bounded at 2,000 entries.
    unsafe {
        let Ok(mut current) = GetTopWindow(None) else {
            return entries;
        };
        for _ in 0..2_000 {
            if current.is_invalid() {
                break;
            }
            let visible_flag = IsWindowVisible(current).as_bool();
            let desktop = visible_flag && is_desktop_layer(current);
            let visible = if current == own {
                visible_flag
            } else if desktop {
                true
            } else {
                visible_flag && !IsIconic(current).as_bool()
            };
            if current == own || visible {
                entries.push(ZEntry {
                    hwnd: current.0 as isize,
                    visible,
                    topmost: tracker::is_topmost(current.0 as isize),
                    desktop,
                });
            }
            let Ok(next) = GetWindow(current, GW_HWNDNEXT) else {
                break;
            };
            current = next;
        }
    }
    entries
}

/// Computes the minimal Z-order transition to keep `own` visible immediately
/// above the highest visible desktop/wallpaper layer and beneath every open
/// window above that desktop.
fn plan_z_order(entries: &[ZEntry], own: isize) -> ZAction {
    let own_pos = entries.iter().position(|entry| entry.hwnd == own);
    let (own_visible, own_topmost) = own_pos
        .map(|index| (entries[index].visible, entries[index].topmost))
        .unwrap_or((false, false));
    let show = !own_visible;

    let Some(desktop_pos) = entries
        .iter()
        .position(|entry| entry.hwnd != own && entry.desktop && entry.visible)
    else {
        return ZAction::Bottom { show };
    };
    let desktop_topmost = entries[desktop_pos].topmost;

    if let Some(pos) = own_pos
        && own_visible
        && own_topmost == desktop_topmost
        && pos < desktop_pos
        && entries[pos + 1..desktop_pos]
            .iter()
            .all(|entry| !entry.visible || entry.desktop)
    {
        return ZAction::Keep;
    }

    if let Some(anchor) = entries[..desktop_pos]
        .iter()
        .rev()
        .find(|entry| entry.hwnd != own && entry.visible && entry.topmost == desktop_topmost)
    {
        return ZAction::After {
            anchor: anchor.hwnd,
            demote_first: own_topmost && !desktop_topmost,
            promote_first: !own_topmost && desktop_topmost,
            show,
        };
    }

    if desktop_topmost {
        ZAction::TopOfTopmost { show }
    } else {
        ZAction::TopOfNonTopmost {
            demote_first: own_topmost,
            show,
        }
    }
}

/// Applies `action` to our own desktop-date window. Returns `false` only if
/// `SetWindowPos` failed (for example, if the anchor window closed mid-call).
fn apply_z_action(hwnd: HWND, action: ZAction) -> bool {
    let flags = |show: bool| {
        let base = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
        if show { base | SWP_SHOWWINDOW } else { base }
    };
    // SAFETY: Changes only the Z-order / visibility of our own window.
    unsafe {
        match action {
            ZAction::Keep => true,
            ZAction::After {
                anchor,
                demote_first,
                promote_first,
                show,
            } => {
                if demote_first {
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_NOTOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOREDRAW,
                    );
                } else if promote_first {
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOREDRAW,
                    );
                }
                SetWindowPos(hwnd, Some(HWND(anchor as *mut _)), 0, 0, 0, 0, flags(show)).is_ok()
            }
            ZAction::TopOfNonTopmost { demote_first, show } => {
                let after = if demote_first {
                    HWND_NOTOPMOST
                } else {
                    HWND_TOP
                };
                SetWindowPos(hwnd, Some(after), 0, 0, 0, 0, flags(show)).is_ok()
            }
            ZAction::TopOfTopmost { show } => {
                SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags(show)).is_ok()
            }
            ZAction::Bottom { show } => {
                SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, flags(show)).is_ok()
            }
        }
    }
}

#[cfg(test)]
mod tests;
