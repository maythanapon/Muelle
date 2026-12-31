//! Which display each desktop icon was left on, for the changes that nobody
//! can note beforehand: a display plugged in or out, which Explorer lays the
//! icons out for before anyone is told, and a sign-in, where Muelle starts
//! while Explorer is still filling the desktop (#292).
//!
//! One layout is kept for each arrangement of the displays. They are noted
//! when the user leaves the desktop, and outlive the session on disk only when
//! Windows ends it with Muelle running: after quitting Muelle the user may
//! rearrange the icons, and an old layout would undo that.

use std::{env, fs, path::PathBuf, sync::Mutex};

use windows::{
    Win32::{
        Foundation::{ERROR_SUCCESS, POINT, RECT},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_READ, REG_CREATE_KEY_DISPOSITION, REG_CREATED_NEW_KEY,
            REG_OPTION_VOLATILE, RegCloseKey, RegCreateKeyExW,
        },
    },
    core::w,
};

use super::inside;

/// Arrangements remembered: home, work and a projector, with room to spare.
const MAX_LAYOUTS: usize = 5;

/// An item, by its parsing name (its ID list changes with the file), and the
/// top-left of its cell in screen pixels.
pub(super) type Named = (String, POINT);

#[derive(Clone, Debug, PartialEq)]
struct Layout {
    /// The displays' rectangles, sorted.
    screens: Vec<RECT>,
    icons: Vec<Named>,
}

#[derive(Debug, PartialEq)]
pub(super) struct Memory {
    /// The last one noted first.
    layouts: Vec<Layout>,
    /// Read at the first start since the user signed in, and not used yet.
    signed_in: bool,
}

pub(super) static MEMORY: Mutex<Memory> = Mutex::new(Memory {
    layouts: Vec::new(),
    signed_in: false,
});

impl Memory {
    pub(super) fn is_empty(&self) -> bool {
        self.layouts.is_empty()
    }

    /// Whether the icons of the last session are still to be checked; once.
    pub(super) fn take_sign_in(&mut self) -> bool {
        std::mem::take(&mut self.signed_in)
    }

    /// Notes a layout; whether it is news.
    pub(super) fn note(&mut self, screens: Vec<RECT>, icons: Vec<Named>) -> bool {
        let layout = Layout { screens, icons };
        if self.layouts.first() == Some(&layout) {
            return false;
        }
        self.layouts.retain(|other| other.screens != layout.screens);
        self.layouts.insert(0, layout);
        self.layouts.truncate(MAX_LAYOUTS);
        true
    }

    /// Where the icons belong with these displays. In an arrangement not seen
    /// before, those last on the main display stay on the main one; where the
    /// others go is Explorer's choice.
    pub(super) fn wanted(&self, screens: &[RECT]) -> Vec<Named> {
        if let Some(layout) = self.layouts.iter().find(|layout| layout.screens == screens) {
            return layout.icons.clone();
        }
        let (Some(last), Some(main)) = (self.layouts.first(), main_display(screens)) else {
            return Vec::new();
        };
        let Some(old) = main_display(&last.screens) else {
            return Vec::new();
        };
        last.icons
            .iter()
            .filter(|(_, at)| inside(old, *at))
            .map(|(name, at)| {
                // A smaller main display must not turn them into another's.
                let at = POINT {
                    x: at
                        .x
                        .min(main.right - 1 - (old.right - at.x).min(main.right / 2)),
                    y: at
                        .y
                        .min(main.bottom - 1 - (old.bottom - at.y).min(main.bottom / 2)),
                };
                (name.clone(), at)
            })
            .collect()
    }

    fn to_text(&self) -> String {
        let mut text = String::new();
        for layout in &self.layouts {
            let sides: Vec<String> = layout
                .screens
                .iter()
                .flat_map(|r| [r.left, r.top, r.right, r.bottom])
                .map(|side| side.to_string())
                .collect();
            text += &format!("[{}]\n", sides.join(" "));
            for (name, at) in &layout.icons {
                text += &format!("{} {} {name}\n", at.x, at.y);
            }
        }
        text
    }

    /// Lines that make no sense are left out: at worst an icon is not known.
    fn from_text(text: &str) -> Vec<Layout> {
        let mut layouts: Vec<Layout> = Vec::new();
        for line in text.lines() {
            if let Some(sides) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                let sides: Vec<i32> = sides.split(' ').filter_map(|s| s.parse().ok()).collect();
                let screens = sides
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&[left, top, right, bottom]| RECT {
                        left,
                        top,
                        right,
                        bottom,
                    })
                    .collect();
                layouts.push(Layout {
                    screens,
                    icons: Vec::new(),
                });
                continue;
            }
            let mut parts = line.splitn(3, ' ');
            if let (Some(x), Some(y), Some(name), Some(layout)) = (
                parts.next().and_then(|x| x.parse().ok()),
                parts.next().and_then(|y| y.parse().ok()),
                parts.next(),
                layouts.last_mut(),
            ) {
                layout.icons.push((name.to_owned(), POINT { x, y }));
            }
        }
        layouts.retain(|layout| !layout.screens.is_empty());
        layouts.truncate(MAX_LAYOUTS);
        layouts
    }

    pub(super) fn save(&self) {
        let file = file();
        let saved = file
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&file, self.to_text()));
        if let Err(error) = saved {
            crate::log::line(&format!("posición de los iconos del escritorio: {error}"));
        }
    }

    /// Reads the last session's layouts. Those of this one are not read back:
    /// the icons may have been moved while Muelle was not running.
    pub(super) fn load(&mut self) {
        if !first_start_since_sign_in() || !crate::autostart::is_enabled() {
            return;
        }
        if let Ok(text) = fs::read_to_string(file()) {
            self.layouts = Self::from_text(&text);
            self.signed_in = !self.layouts.is_empty();
        }
    }

    pub(super) fn forget(&mut self) {
        self.layouts.clear();
        self.signed_in = false;
        // Often there is none.
        let _ = fs::remove_file(file());
    }
}

/// The main display is the one that starts at the origin.
fn main_display(screens: &[RECT]) -> Option<RECT> {
    screens
        .iter()
        .copied()
        .find(|screen| screen.left == 0 && screen.top == 0)
}

fn file() -> PathBuf {
    PathBuf::from(env::var_os("LOCALAPPDATA").unwrap_or_default())
        .join("Muelle")
        .join("desktop-icons")
}

/// A volatile key lives until the user signs out, so only the first start of
/// a session creates it.
fn first_start_since_sign_in() -> bool {
    let mut key = HKEY::default();
    let mut made = REG_CREATE_KEY_DISPOSITION::default();
    // SAFETY: Constant names and valid outputs; the key is closed once.
    unsafe {
        let opened = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Muelle.Session"),
            None,
            None,
            REG_OPTION_VOLATILE,
            KEY_READ,
            None,
            &raw mut key,
            Some(&raw mut made),
        );
        if opened != ERROR_SUCCESS {
            return false;
        }
        let _ = RegCloseKey(key);
    }
    made == REG_CREATED_NEW_KEY
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: RECT = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    const RIGHT: RECT = RECT {
        left: 1920,
        top: 0,
        right: 3840,
        bottom: 1080,
    };
    const ABOVE: RECT = RECT {
        left: 0,
        top: -1440,
        right: 2560,
        bottom: 0,
    };

    fn at(name: &str, x: i32, y: i32) -> Named {
        (name.to_owned(), POINT { x, y })
    }

    fn memory() -> Memory {
        Memory {
            layouts: Vec::new(),
            signed_in: false,
        }
    }

    #[test]
    fn a_display_that_comes_back_gets_the_layout_it_had() {
        let mut memory = memory();
        let both = vec![at("a", 10, 10), at("b", 1930, 10)];
        assert!(memory.note(vec![LAPTOP, RIGHT], both.clone()));
        assert!(!memory.note(vec![LAPTOP, RIGHT], both.clone()), "not news");
        // Unplugged: every icon is on the only display left.
        assert!(memory.note(vec![LAPTOP], vec![at("a", 10, 10), at("b", 110, 10)]));
        assert_eq!(memory.wanted(&[LAPTOP, RIGHT]), both);
    }

    #[test]
    fn with_another_screen_the_icons_of_the_main_display_stay_there() {
        let mut memory = memory();
        memory.note(
            vec![LAPTOP, RIGHT],
            vec![at("a", 10, 10), at("b", 1930, 10)],
        );
        assert_eq!(memory.wanted(&[ABOVE, LAPTOP]), vec![at("a", 10, 10)]);
        // Never taken for another display's because the main one got smaller.
        let small = RECT {
            right: 1280,
            bottom: 720,
            ..LAPTOP
        };
        memory.note(vec![LAPTOP], vec![at("far", 1800, 950)]);
        let wanted = memory.wanted(&[small, ABOVE]);
        assert!(inside(small, wanted[0].1), "{wanted:?}");
    }

    #[test]
    fn layouts_survive_a_restart_and_the_oldest_makes_room() {
        let mut memory = memory();
        assert!(memory.is_empty() && memory.wanted(&[LAPTOP]).is_empty());
        for width in 1..=7 {
            let screen = RECT {
                right: width * 100,
                ..LAPTOP
            };
            memory.note(
                vec![screen],
                vec![at("C:\\Users\\x\\Desktop\\mi  foto 1.png", -5, 7)],
            );
        }
        assert_eq!(memory.layouts.len(), MAX_LAYOUTS);
        assert_eq!(memory.layouts[0].screens[0].right, 700);
        assert_eq!(Memory::from_text(&memory.to_text()), memory.layouts);
        assert!(Memory::from_text("basura\n10 10 sin pantalla\n[]\n").is_empty());
    }
}
