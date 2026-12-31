use super::*;

const CELL: POINT = POINT { x: 100, y: 100 };

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

/// Two side-by-side displays after Muelle quits: the taskbar is back, so
/// each work area ends 48 px above the bottom.
fn displays() -> Vec<Display> {
    vec![
        Display {
            screen: rect(0, 0, 1920, 1080),
            work: rect(0, 0, 1920, 1032),
        },
        Display {
            screen: rect(1920, 0, 3840, 1080),
            work: rect(1920, 0, 3840, 1032),
        },
    ]
}

fn icon(id: u8, x: i32, y: i32) -> Icon {
    Icon {
        id: vec![id],
        at: POINT { x, y },
    }
}

#[test]
fn an_icon_moved_to_another_display_goes_back_to_the_nearest_free_cell_of_its_own() {
    // The bottom row of the right display no longer fits, and Explorer put
    // that icon on the left display.
    let before = [icon(1, 1930, 10), icon(2, 1930, 950)];
    let now = [icon(1, 1930, 10), icon(2, 10, 10)];
    assert_eq!(
        plan(&before, &now, &displays(), CELL, true),
        vec![(1, POINT { x: 1930, y: 910 })]
    );
}

#[test]
fn an_icon_explorer_kept_on_its_display_is_left_alone() {
    let before = [icon(1, 1930, 950)];
    let now = [icon(1, 1930, 850)];
    assert!(plan(&before, &now, &displays(), CELL, true).is_empty());
}

#[test]
fn icons_moved_together_get_different_cells() {
    let before = [icon(1, 1930, 10), icon(2, 1930, 950), icon(3, 2030, 950)];
    let now = [icon(1, 1930, 10), icon(2, 10, 10), icon(3, 10, 110)];
    let moves = plan(&before, &now, &displays(), CELL, true);
    assert_eq!(
        moves,
        vec![
            (1, POINT { x: 1930, y: 910 }),
            (2, POINT { x: 2030, y: 910 })
        ]
    );
}

#[test]
fn a_moved_icon_never_lands_on_another_icon() {
    let before = [icon(1, 1930, 910), icon(2, 1930, 950)];
    let now = [icon(1, 1930, 910), icon(2, 10, 10)];
    assert_eq!(
        plan(&before, &now, &displays(), CELL, true),
        vec![(1, POINT { x: 2030, y: 910 })]
    );
}

#[test]
fn an_icon_whose_display_is_full_stays_where_explorer_put_it() {
    // The left display has room for two icons; both cells are taken.
    let displays = [
        Display {
            screen: rect(0, 0, 200, 200),
            work: rect(0, 0, 200, 100),
        },
        Display {
            screen: rect(200, 0, 400, 200),
            work: rect(200, 0, 400, 200),
        },
    ];
    let before = [icon(1, 0, 0), icon(2, 100, 0), icon(3, 0, 100)];
    let now = [icon(1, 0, 0), icon(2, 100, 0), icon(3, 200, 0)];
    assert!(plan(&before, &now, &displays, CELL, true).is_empty());
}

#[test]
fn icons_unknown_before_or_off_every_display_are_left_alone() {
    let before = [icon(1, -500, -500)];
    let now = [icon(1, 10, 10), icon(2, 1930, 10)];
    assert!(plan(&before, &now, &displays(), CELL, true).is_empty());
}

#[test]
fn off_the_grid_an_icon_goes_back_to_its_very_spot_inside_the_work_area() {
    let before = [icon(1, 1937, 311), icon(2, 2211, 1001)];
    let now = [icon(1, 10, 10), icon(2, 110, 10)];
    assert_eq!(
        plan(&before, &now, &displays(), CELL, false),
        vec![
            (0, POINT { x: 1937, y: 311 }),
            (1, POINT { x: 2211, y: 932 })
        ]
    );
}

#[test]
fn a_whole_display_taken_elsewhere_comes_back_without_overlaps() {
    // Explorer brought back an old layout with every icon on the right.
    let before: Vec<Icon> = (0..130)
        .map(|n| icon(n, i32::from(n / 10) * 100, i32::from(n % 10) * 100))
        .collect();
    let now: Vec<Icon> = (0..130)
        .map(|n| icon(n, 1930 + i32::from(n / 10) * 100, i32::from(n % 10) * 100))
        .collect();
    for snaps in [true, false] {
        let moves = plan(&before, &now, &displays(), CELL, snaps);
        let mut spots: Vec<_> = moves.iter().map(|(_, to)| (to.x, to.y)).collect();
        spots.sort_unstable();
        spots.dedup();
        assert_eq!(spots.len(), 130, "snaps: {snaps}");
        assert!(
            spots
                .iter()
                .all(|&(x, y)| x + 100 <= 1920 && y + 100 <= 1032)
        );
    }
}

#[test]
fn each_display_keeps_its_own_grid() {
    // The main display's cells are 95x125; this one's, at another scale, 76x105.
    let main = POINT { x: 95, y: 125 };
    let at = |x, y| POINT { x, y };
    let icons = [at(1934, 30), at(1934, 135), at(2010, 30), at(2162, 240)];
    assert_eq!(pitch(&icons, main), at(76, 105));
    assert_eq!(pitch(&icons[..1], main), main);
}

#[test]
fn old_positions_are_kept_until_explorer_leaves_the_icons_alone() {
    let mut hold = Hold {
        before: None,
        until: None,
        clean: 0,
        tries: 0,
        late: 0,
        running: true,
    };
    assert!(!hold.after(Outcome::InPlace));
    // Explorer moved them late: the count starts again.
    assert!(!hold.after(Outcome::Moved));
    assert!(!hold.after(Outcome::InPlace));
    assert!(hold.after(Outcome::InPlace));
    // Something keeps moving them: Muelle gives up.
    (hold.clean, hold.tries) = (0, 0);
    assert!((1..MAX_TRIES).all(|_| !hold.after(Outcome::Moved)));
    assert!(hold.after(Outcome::Moved));
    // A desktop that arranges itself is never looked at twice.
    (hold.clean, hold.tries) = (0, 0);
    assert!(hold.after(Outcome::Arranged));
}

#[test]
fn cells_follow_the_grid_and_fit_inside_the_work_area() {
    let spots: Vec<POINT> = cells(POINT { x: 15, y: 40 }, rect(0, 28, 220, 260), CELL).collect();
    assert_eq!(
        spots,
        vec![
            POINT { x: 15, y: 40 },
            POINT { x: 15, y: 140 },
            POINT { x: 115, y: 40 },
            POINT { x: 115, y: 140 },
        ]
    );
}

#[test]
fn an_icon_is_known_by_its_parsing_name() {
    let _com = Mta::enter();
    let this_pc = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
    let mut id = std::ptr::null_mut();
    // SAFETY: The ID list is copied, then freed once.
    let icon = unsafe {
        let name = windows::core::HSTRING::from(this_pc);
        let parsed =
            windows::Win32::UI::Shell::SHParseDisplayName(&name, None, &raw mut id, 0, None);
        assert!(parsed.is_ok());
        let size = ILGetSize(Some(id)) as usize;
        let bytes = std::slice::from_raw_parts(id.cast::<u8>(), size).to_vec();
        CoTaskMemFree(Some(id.cast()));
        Icon {
            id: bytes,
            at: POINT { x: 3, y: 4 },
        }
    };
    let named = named(&[icon]);
    assert_eq!(
        named,
        vec![Some((this_pc.to_owned(), POINT { x: 3, y: 4 }))]
    );
}

#[test]
fn an_icon_without_a_name_does_not_give_its_place_to_the_next_ones() {
    let now = [icon(1, 10, 10), icon(2, 10, 110), icon(3, 10, 210)];
    let named = |name: &str, x: i32, y: i32| (name.to_owned(), POINT { x, y });
    let names = [Some(named("a", 10, 10)), None, Some(named("c", 10, 210))];
    let wanted = [
        named("a", 1930, 10),
        named("b", 1930, 110),
        named("c", 1930, 210),
    ];
    assert_eq!(
        remembered(&now, &names, &wanted),
        vec![icon(1, 1930, 10), icon(3, 1930, 210)]
    );
}

/// Reads Explorer's desktop view without moving anything: run by hand with
/// `cargo test -p muelle-shell desktop_icons::tests::reads_the_desktop -- --ignored --nocapture`.
#[test]
#[ignore = "reads the live desktop"]
fn reads_the_desktop() {
    let _com = Mta::enter();
    let start = Instant::now();
    let Some(desktop) = Desktop::open() else {
        panic!("Explorer's desktop view did not open");
    };
    let icons = desktop.icons();
    let mut spacing = POINT::default();
    // SAFETY: Valid output for the synchronous call.
    assert!(unsafe { desktop.view.GetSpacing(&mut spacing) }.is_ok());
    // SAFETY: Synchronous query.
    let flags = unsafe { desktop.view.GetCurrentFolderFlags() }.unwrap_or(0);
    println!(
        "{} icons, spacing {}x{}, auto-arrange {}, {} ms",
        icons.len(),
        spacing.x,
        spacing.y,
        flags & FWF_AUTOARRANGE.0 as u32 != 0,
        start.elapsed().as_millis()
    );
    for icon in &icons {
        println!("  {} bytes at {},{}", icon.id.len(), icon.at.x, icon.at.y);
    }
    let timed = Instant::now();
    let named = named(&icons);
    println!("names: {} ms", timed.elapsed().as_millis());
    let mut names: Vec<_> = named.iter().flatten().map(|(name, _)| name).collect();
    assert_eq!(names.len(), icons.len());
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), icons.len(), "every icon has its own name");
    let timed = Instant::now();
    let limited = read_with_limit().unwrap_or_default();
    println!(
        "bounded read: {} icons, {} ms",
        limited.len(),
        timed.elapsed().as_millis()
    );
    assert_eq!(limited, icons);
}

#[test]
fn icons_get_the_room_between_the_bar_and_the_dock_of_their_display() {
    let [left, right] = displays()[..] else {
        panic!("two displays");
    };
    let bar = rect(0, 0, 1920, 35);
    let dock = rect(0, 975, 1920, 1080);
    assert_eq!(without(left, &[bar, dock]), rect(0, 35, 1920, 975));
    assert_eq!(without(right, &[bar, dock]), right.work);
    assert_eq!(without(left, &[]), left.work);
    // Docks on the sides, and one shallower than the taskbar's own strip.
    let sides = [rect(1920, 0, 2020, 1080), rect(3740, 0, 3840, 1080)];
    assert_eq!(without(right, &sides), rect(2020, 0, 3740, 1032));
    assert_eq!(without(left, &[rect(0, 1060, 1920, 1080)]), left.work);
    // Never an area with no room at all.
    assert_eq!(without(left, &[bar, rect(0, 20, 1920, 1080)]), left.work);
}

/// Rearranges the live desktop for a moment, and puts it back.
/// `cargo test -p muelle-shell desktop_icons::tests::the_desktop_keeps_clear -- --ignored --nocapture`.
#[test]
#[ignore = "rearranges the live desktop for a moment"]
fn the_desktop_keeps_clear_of_the_strips() {
    let _com = Mta::enter();
    let Some(desktop) = Desktop::open() else {
        panic!("Explorer's desktop view did not open");
    };
    let main = super::displays()[0];
    let Display { screen, work } = main;
    let strips = [
        rect(screen.left, screen.top, screen.right, screen.top + 60),
        rect(
            screen.left,
            screen.bottom - 160,
            screen.right,
            screen.bottom,
        ),
    ];
    let clear = without(main, &strips);
    let on_main = |icons: Vec<Icon>| -> Vec<Icon> {
        icons
            .into_iter()
            .filter(|icon| inside(screen, icon.at))
            .collect()
    };
    release();
    let before = desktop.icons();
    keep_clear(strips.to_vec());
    thread::sleep(FIT_DELAY + Duration::from_millis(1200));
    let during = on_main(desktop.icons());
    let area = super::displays()[0].work;
    release();
    thread::sleep(Duration::from_millis(500));
    let after = desktop.icons();
    let mut spacing = POINT::default();
    // SAFETY: Valid output for the synchronous call.
    assert!(unsafe { desktop.view.GetSpacing(&mut spacing) }.is_ok());
    println!(
        "{clear:?} {spacing:?}\n{:?}",
        during.iter().map(|i| i.at).collect::<Vec<_>>()
    );
    assert_eq!(area, work, "the real work area is back");
    assert!(!during.is_empty());
    for icon in &during {
        assert!(icon.at.y >= clear.top && icon.at.y + spacing.y * 3 / 4 <= clear.bottom);
    }
    assert_eq!(after, before);
}

#[test]
fn an_icon_is_under_the_bar_or_the_dock_only_when_they_overlap() {
    let (bar, dock) = (rect(0, 0, 1920, 35), rect(0, 975, 1920, 1080));
    let at = |y| POINT { x: 0, y };
    assert!(under(at(5), CELL, bar));
    assert!(!under(at(35), CELL, bar));
    assert!(!under(at(900), CELL, dock));
    assert!(under(at(901), CELL, dock));
    assert!(!under(POINT { x: 2000, y: 5 }, CELL, bar));
}

/// Explorer lays the icons out again without announcing it, as it does at
/// sign-in. Rearranges the live desktop for a few seconds, and puts it back.
#[test]
#[ignore = "rearranges the live desktop for a few seconds"]
fn a_layout_explorer_undoes_is_done_again() {
    let _com = Mta::enter();
    let Some(desktop) = Desktop::open() else {
        panic!("Explorer's desktop view did not open");
    };
    let screen = super::displays()[0].screen;
    let strips = [
        rect(screen.left, screen.top, screen.right, screen.top + 60),
        rect(
            screen.left,
            screen.bottom - 160,
            screen.right,
            screen.bottom,
        ),
    ];
    let covered = || desktop.covered(&desktop.icons(), &strips);
    release();
    let before = desktop.icons();
    keep_clear(strips.to_vec());
    // Undone right after the layout, before it was noted.
    thread::sleep(FIT_DELAY + Duration::from_millis(250));
    lay_out(&[]);
    assert!(covered(), "the desktop has too few icons to test with");
    thread::sleep(LOOKS[0] + Duration::from_millis(1200));
    assert!(!covered(), "the first look");
    // Going to the desktop brings the next look forward.
    lay_out(&[]);
    assert!(covered());
    desktop_visited();
    thread::sleep(Duration::from_millis(900));
    assert!(!covered(), "a visit while looks are left");
    // And once there are no looks left.
    thread::sleep(LOOKS[2] + Duration::from_millis(1500));
    lay_out(&[]);
    thread::sleep(Duration::from_millis(1500));
    assert!(covered(), "nothing looks on its own any more");
    if desktop.arranges_itself() {
        desktop_visited();
        thread::sleep(Duration::from_millis(900));
        assert!(!covered(), "a later visit");
    }
    release();
    thread::sleep(Duration::from_millis(500));
    assert_eq!(desktop.icons(), before);
}

#[test]
fn only_displays_with_a_strip_change() {
    let all = displays();
    let bar = rect(0, 0, 1920, 35);
    let [change] = changes(&all, &[bar])[..] else {
        panic!("one display");
    };
    assert_eq!(change.work, all[0].work);
    assert_eq!(change.clear, without(all[0], &[bar]));
    // A display above and to the left of the main one, in negative coordinates.
    let far = Display {
        screen: rect(-2560, -300, 0, 1140),
        work: rect(-2560, -300, 0, 1100),
    };
    let [change] = changes(&[all[0], far], &[rect(-2560, -300, 0, -250)])[..] else {
        panic!("one display");
    };
    assert_eq!(change.clear, rect(-2560, -250, 0, 1100));
    assert!(changes(&all, &[]).is_empty());
}

#[test]
fn an_interrupted_layout_is_undone_only_where_it_is_still_in_place() {
    let all = displays();
    let strips = [rect(0, 0, 1920, 35), rect(1920, 0, 3840, 35)];
    let made = changes(&all, &strips);
    assert_eq!(made.len(), 2);
    let mut now = all.to_vec();
    for (display, change) in now.iter_mut().zip(&made) {
        display.work = change.clear;
    }
    assert_eq!(still_shrunk(&now, &made), [all[0].work, all[1].work]);
    // Windows, or another program, set one of them since.
    now[1].work = rect(1920, 0, 3840, 1000);
    assert_eq!(still_shrunk(&now, &made), [all[0].work]);
    // A display unplugged since, and one already back.
    assert!(still_shrunk(&all[..1], &made).is_empty());
}

#[test]
fn the_record_of_an_interrupted_layout_survives_and_ignores_damage() {
    let made = changes(
        &displays(),
        &[rect(0, 0, 1920, 35), rect(1920, 0, 3840, 35)],
    );
    let text = record(&made);
    assert_eq!(parse_record(&text), made);
    // Cut in the middle of the last number: not a smaller number.
    assert_eq!(parse_record(&text[..text.len() - 2]), made[..1]);
    assert!(parse_record("").is_empty() && parse_record("1 2 x 4 5 6 7 8\n").is_empty());
}

/// Ends in the middle of a layout, as if killed: no one tells Explorer or any
/// window, so nothing on screen moves.
#[test]
#[ignore = "changes the live work area for an instant"]
fn the_work_area_comes_back_after_an_interrupted_layout() {
    let _dpi = crate::system::PerMonitorDpi::enter();
    let before: Vec<RECT> = super::displays().iter().map(|d| d.work).collect();
    let screen = super::displays()[0].screen;
    let strip = rect(screen.left, screen.top, screen.right, screen.top + 60);
    let made = changes(&super::displays(), &[strip]);
    let Ok(shrunk) = Shrunk::start(shrunk_file(), made) else {
        panic!("no record");
    };
    std::mem::forget(shrunk);
    let during = super::displays()[0].work;
    recover();
    let after: Vec<RECT> = super::displays().iter().map(|d| d.work).collect();
    assert_eq!(after, before);
    assert_ne!(during, before[0]);
    assert!(!shrunk_file().exists());
}

/// Turns "Auto arrange icons" off for a moment, and back on.
#[test]
#[ignore = "changes the live desktop's arrangement for a moment"]
fn only_covered_icons_placed_by_hand_move_and_they_come_back() {
    struct Arrange<'a>(&'a Desktop, bool);
    impl Arrange<'_> {
        fn set(&self, on: bool) {
            let flag = FWF_AUTOARRANGE.0 as u32;
            // SAFETY: Synchronous COM call on this thread's apartment.
            let set = unsafe {
                self.0
                    .view
                    .SetCurrentFolderFlags(flag, if on { flag } else { 0 })
            };
            assert!(set.is_ok());
        }
    }
    impl Drop for Arrange<'_> {
        fn drop(&mut self) {
            self.set(self.1);
        }
    }
    let _com = Mta::enter();
    let Some(desktop) = Desktop::open() else {
        panic!("Explorer's desktop view did not open");
    };
    let places = |icons: &[Icon]| icons.iter().map(|i| (i.at.x, i.at.y)).collect::<Vec<_>>();
    let arranged = desktop.icons();
    println!("arranged {:?}", places(&arranged));
    let screen = super::displays()[0].screen;
    let strips = [rect(screen.left, screen.top, screen.right, screen.top + 60)];
    {
        let arrange = Arrange(&desktop, desktop.arranges_itself());
        arrange.set(false);
        assert!(!desktop.arranges_itself());
        // Windows itself may align the icons again as the setting changes.
        thread::sleep(Duration::from_millis(2500));
        let before = desktop.icons();
        println!("by hand  {:?}", places(&before));
        assert!(
            desktop.covered(&desktop.icons(), &strips),
            "no icon to test with"
        );
        keep_clear(strips.to_vec());
        thread::sleep(FIT_DELAY + LOOKS[0] + Duration::from_millis(900));
        let aside = desktop.icons();
        assert!(!desktop.covered(&aside, &strips), "a layout or a look");
        for (old, new) in before.iter().zip(&aside) {
            let hidden = desktop.covered(std::slice::from_ref(old), &strips);
            assert!(hidden || old == new, "one that was not covered moved");
        }
        desktop_visited();
        work_area_changed();
        thread::sleep(FIT_DELAY * 2 + Duration::from_millis(700));
        assert_eq!(desktop.icons(), aside, "a visit or a new work area");
        release();
        thread::sleep(Duration::from_millis(500));
        assert_eq!(desktop.icons(), before, "quitting");
    }
    thread::sleep(Duration::from_millis(500));
    println!("again    {:?}", places(&desktop.icons()));
    assert_eq!(desktop.icons(), arranged);
}

const BAR: RECT = RECT {
    left: 0,
    top: 0,
    right: 1920,
    bottom: 35,
};

/// The icons after the moves `strips` ask for, and those left aside.
fn step(
    moved: &[aside::Moved],
    now: &[Icon],
    strips: &[RECT],
    snaps: bool,
) -> (Vec<Icon>, Vec<aside::Moved>) {
    let moves = aside::plan(moved, now, &displays(), strips, CELL, snaps);
    let mut after = now.to_vec();
    for made in &moves {
        after[made.index].at = made.to;
    }
    let left = aside::aside(moved, now, &moves, &after);
    (after, left)
}

#[test]
fn only_icons_under_the_bar_step_aside_and_they_go_back() {
    // Two in the first column, one under the bar in the second, one far away.
    let before = [
        icon(1, 10, 2),
        icon(2, 10, 2 + CELL.y),
        icon(3, 10 + CELL.x, 2),
        icon(4, 1000, 502),
    ];
    let (during, moved) = step(&[], &before, &[BAR], true);
    assert_eq!((&during[1], &during[3]), (&before[1], &before[3]));
    assert_eq!(
        during[2].at,
        POINT {
            x: 10 + CELL.x,
            y: 2 + CELL.y
        }
    );
    for (index, icon) in during.iter().enumerate() {
        assert!(!under(icon.at, CELL, BAR));
        let spots: Vec<POINT> = during.iter().map(|icon| icon.at).collect();
        assert!(free(&spots, index, icon.at, CELL), "two in one cell");
    }
    assert_eq!(moved.len(), 2);
    // Looking again moves nothing, and remembers them.
    assert_eq!(
        step(&moved, &during, &[BAR], true),
        (during.clone(), moved.clone())
    );
    // No bar any more: each to its own spot.
    let (after, left) = step(&moved, &during, &[], true);
    assert_eq!(after, before);
    assert!(left.is_empty());
}

#[test]
fn an_icon_the_user_moved_since_is_not_taken_back() {
    let (mut now, moved) = step(&[], &[icon(1, 10, 2)], &[BAR], true);
    now[0].at = POINT { x: 810, y: 402 };
    let (after, left) = step(&moved, &now, &[], true);
    assert_eq!(after, now);
    assert!(left.is_empty());
}

#[test]
fn off_the_grid_an_icon_stops_right_below_the_bar() {
    let (after, _) = step(&[], &[icon(1, 333, 7)], &[BAR], false);
    assert_eq!(after[0].at, POINT { x: 333, y: 35 });
}

#[test]
fn an_icon_whose_spot_was_taken_stays_aside() {
    let (mut now, moved) = step(&[], &[icon(1, 10, 2)], &[BAR], true);
    now.push(icon(2, 10, 2));
    let (after, left) = step(&moved, &now, &[], true);
    assert_eq!(after, now);
    assert_eq!(left, moved);
}
