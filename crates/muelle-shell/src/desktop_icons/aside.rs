//! Icons placed by hand that an Intelligent menu bar or Dock covers.
//!
//! Explorer does not lay out a desktop that does not arrange itself, so the
//! covered icons, and only those, step aside to the nearest free spot. Each
//! goes back to its own once nothing covers it, unless the user moved it since.

use std::thread;

use windows::Win32::{
    Foundation::{POINT, RECT},
    UI::Shell::FWF_SNAPTOGRID,
};

use super::{Desktop, Display, FIT, FIT_DELAY, Icon, cells, distance, free, inside, pitch, under};

/// An icon that stepped aside.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Moved {
    pub id: Vec<u8>,
    /// Where the user had it.
    pub from: POINT,
    /// Where it was left. Anywhere else, the user has moved it since.
    pub to: POINT,
}

/// An icon to move, as an index into the icons there are now.
#[derive(Debug, PartialEq)]
pub(super) struct Move {
    pub index: usize,
    pub from: POINT,
    pub to: POINT,
}

/// The icons to move so that none is under `strips`, and those that can go
/// back. One with no free spot left on its display stays where it is.
pub(super) fn plan(
    moved: &[Moved],
    now: &[Icon],
    displays: &[Display],
    strips: &[RECT],
    spacing: POINT,
    snaps: bool,
) -> Vec<Move> {
    let display_of = |at: POINT| {
        let middle = POINT {
            x: at.x + spacing.x / 2,
            y: at.y + spacing.y / 2,
        };
        displays
            .iter()
            .find(|display| inside(display.screen, middle))
    };
    let covered = |at| strips.iter().any(|strip| under(at, spacing, *strip));
    let mut taken: Vec<POINT> = now.iter().map(|icon| icon.at).collect();
    let target = |index: usize, taken: &[POINT]| -> Option<Move> {
        let icon = &now[index];
        let from = origin(moved, icon).unwrap_or(icon.at);
        let home = display_of(from)?;
        let near: Vec<POINT> = now
            .iter()
            .map(|other| other.at)
            .filter(|&at| display_of(at).is_some_and(|display| display.screen == home.screen))
            .collect();
        let cell = if snaps {
            pitch(&near, spacing)
        } else {
            spacing
        };
        let open = |spot: &POINT| free(taken, index, *spot, cell);
        let to = if !covered(from) && open(&from) {
            Some(from)
        } else if covered(icon.at) {
            let clear = super::without(*home, strips);
            let beside = POINT {
                x: from.x.min(clear.right - cell.x).max(clear.left),
                y: from.y.min(clear.bottom - cell.y).max(clear.top),
            };
            (!snaps && open(&beside)).then_some(beside).or_else(|| {
                cells(from, clear, cell)
                    .filter(open)
                    .min_by_key(|spot| distance(*spot, from))
            })
        } else {
            None
        };
        to.filter(|&to| to != icon.at)
            .map(|to| Move { index, from, to })
    };
    // The shortest move first, so that no icon takes the spot next to another.
    let mut left: Vec<usize> = (0..now.len()).collect();
    let mut moves = Vec::new();
    while let Some(next) = left
        .iter()
        .filter_map(|&index| target(index, &taken))
        .min_by_key(|made| distance(made.from, made.to))
    {
        taken[next.index] = next.to;
        left.retain(|&index| index != next.index);
        moves.push(next);
    }
    moves
}

/// Where the user had `icon`, if it stepped aside and is still there.
fn origin(moved: &[Moved], icon: &Icon) -> Option<POINT> {
    moved
        .iter()
        .find(|moved| moved.id == icon.id && moved.to == icon.at)
        .map(|moved| moved.from)
}

/// The icons that are aside once `moves` were made, by where Explorer really
/// left them: it may align them to its grid.
pub(super) fn aside(
    moved: &[Moved],
    before: &[Icon],
    moves: &[Move],
    after: &[Icon],
) -> Vec<Moved> {
    before
        .iter()
        .enumerate()
        .filter_map(|(index, icon)| {
            let made = moves.iter().find(|made| made.index == index);
            let from = made.map(|made| made.from).or_else(|| origin(moved, icon))?;
            let to = after.iter().find(|other| other.id == icon.id)?.at;
            (to != from).then(|| Moved {
                id: icon.id.clone(),
                from,
                to,
            })
        })
        .collect()
}

impl Desktop {
    /// Moves the icons that `strips` cover, and back those they no longer do.
    /// Call with `LAYOUT` held.
    pub(super) fn step_aside(&self, strips: &[RECT]) {
        let Some((spacing, flags)) = self.grid() else {
            return;
        };
        let Ok(moved) = FIT.lock().map(|fit| fit.moved.clone()) else {
            return;
        };
        let now = self.icons();
        let snaps = flags & FWF_SNAPTOGRID.0 as u32 != 0;
        let moves = plan(&moved, &now, &super::displays(), strips, spacing, snaps);
        if moves.is_empty() {
            return;
        }
        let places: Vec<_> = moves.iter().map(|made| (made.index, made.to)).collect();
        if let Err(error) = self.place(&now, &places) {
            crate::log::line(&format!(
                "no se pudieron apartar los iconos del escritorio: {error}"
            ));
            return;
        }
        crate::log::line(&format!(
            "iconos del escritorio apartados o devueltos: {}",
            moves.len()
        ));
        thread::sleep(FIT_DELAY);
        let aside = aside(&moved, &now, &moves, &self.icons());
        if let Ok(mut fit) = FIT.lock() {
            fit.moved = aside;
        }
    }
}
