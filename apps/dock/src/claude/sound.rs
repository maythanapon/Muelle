//! The optional sound of Claude Code's notices.

use std::collections::VecDeque;

use windows::{
    Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT, SND_SYSTEM},
    core::PCWSTR,
};

use super::{Kind, Notice};

static FINISHED: &[u8] = include_bytes!("../../../../assets/sounds/claude-finished.wav");
static NEEDS_YOU: &[u8] = include_bytes!("../../../../assets/sounds/claude-needs-you.wav");

/// More than the notices that can be waiting at once.
const REMEMBERED: usize = 32;

/// Plays each notice's sound once, however many displays show it and however
/// often it is looked at.
#[derive(Default)]
pub struct Chime {
    /// The last notices seen, by key and creation time.
    seen: VecDeque<(String, u64)>,
}

impl Chime {
    /// A notice that arrives while not `audible` stays silent afterwards too.
    pub fn shown(&mut self, notice: &Notice, audible: bool) {
        if self.is_new(notice) && audible {
            play(notice.kind);
        }
    }

    fn is_new(&mut self, notice: &Notice) -> bool {
        let id = (notice.key.clone(), notice.created_ms);
        if self.seen.contains(&id) {
            return false;
        }
        if self.seen.len() == REMEMBERED {
            self.seen.pop_front();
        }
        self.seen.push_back(id);
        true
    }
}

fn play(kind: Kind) {
    let sound = match kind {
        Kind::Done => FINISHED,
        Kind::Permission | Kind::Question => NEEDS_YOU,
    };
    // SAFETY: With SND_MEMORY the pointer is a whole WAV file, which is static
    // and so outlives the asynchronous playback.
    let played = unsafe {
        PlaySoundW(
            PCWSTR(sound.as_ptr().cast()),
            None,
            SND_ASYNC | SND_MEMORY | SND_NODEFAULT | SND_SYSTEM,
        )
    };
    if !played.as_bool() {
        muelle_shell::log::line("no se pudo reproducir el sonido del aviso de Claude Code");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::tests::notice;

    #[test]
    fn each_notice_sounds_once() {
        let mut chime = Chime::default();
        let ask = notice("ask", Kind::Permission, 10, 100);
        assert!(chime.is_new(&ask));
        assert!(!chime.is_new(&ask), "looked at again");
        // A session's finished notices share their key.
        assert!(chime.is_new(&notice("done", Kind::Done, 20, 100)));
        assert!(chime.is_new(&notice("done", Kind::Done, 30, 100)));
        assert!(!chime.is_new(&ask), "back once the newer one ended");
    }

    #[test]
    fn an_older_notice_first_seen_later_still_sounds() {
        let mut chime = Chime::default();
        // Also what a clock set back looks like.
        assert!(chime.is_new(&notice("done", Kind::Done, 20, 100)));
        assert!(chime.is_new(&notice("ask", Kind::Permission, 10, 100)));
        assert!(chime.is_new(&notice("same time", Kind::Done, 20, 100)));
    }

    #[test]
    fn a_silenced_notice_does_not_sound_later() {
        let mut chime = Chime::default();
        let ask = notice("ask", Kind::Permission, 10, 100);
        chime.shown(&ask, false);
        assert!(!chime.is_new(&ask));
    }

    #[test]
    #[ignore = "Plays both sounds"]
    fn native_sounds_play_without_blocking() {
        for kind in [Kind::Done, Kind::Permission, Kind::Done] {
            let started = std::time::Instant::now();
            play(kind);
            println!("{kind:?} returned in {:?}", started.elapsed());
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
    }
}
