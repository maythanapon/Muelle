use super::{AccessoriesFace, MAX_SHOWN, Model};
use crate::{
    appearance::{Glass, Look, Material},
    gfx::Gfx,
    weather::{Card, Key, Placement, Sizes, card_spans},
};
use anyhow::Result;
use muelle_config::DockWidget;
use muelle_core::frame::DockEdge;
use muelle_shell::accessories::{Device, Kind, Snapshot, State};
use windows::Win32::{
    Foundation::RECT,
    System::WinRT::{
        CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
        DispatcherQueueOptions,
    },
    UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW},
};

/// Left of any monitor.
const OFF_SCREEN: i32 = -20_000;

const DEVICES: [(&str, Kind, u8); 5] = [
    ("MX Master 3S", Kind::Mouse, 82),
    ("WH-1000XM5", Kind::Headset, 18),
    ("Keychron K2 Pro", Kind::Keyboard, 64),
    ("G Pro X Superlight", Kind::Mouse, 9),
    ("AirPods", Kind::Headset, 100),
];

fn connected(count: usize) -> Snapshot {
    Snapshot {
        state: State::Ready,
        devices: DEVICES[..count]
            .iter()
            .map(|&(name, kind, percent)| Device {
                id: name.into(),
                name: name.into(),
                kind,
                percent: Some(percent),
                conflicting: false,
                active_audio: false,
            })
            .collect(),
        received_at: None,
    }
}

#[test]
fn only_accessories_that_tell_their_charge_make_a_card() {
    assert!(Model::new(&connected(0)).is_none());
    let mut snapshot = connected(2);
    snapshot.devices[0].percent = None;
    let model = Model::new(&snapshot);
    assert!(model.is_some_and(|model| model.lines().eq(["WH-1000XM5: 18%"])));
    // A failed reader's last figures are not current.
    snapshot.state = State::Unavailable;
    assert!(Model::new(&snapshot).is_none());
}

#[test]
fn with_too_many_the_card_shows_the_lowest_and_the_menu_all() {
    let Some(model) = Model::new(&connected(5)) else {
        panic!("five accessories should have a card");
    };
    let names: Vec<_> = model.shown().iter().map(|entry| &*entry.name).collect();
    assert_eq!(names.len(), MAX_SHOWN);
    // The full one is left out; the others keep their places.
    assert_eq!(
        names,
        [
            "MX Master 3S",
            "WH-1000XM5",
            "Keychron K2 Pro",
            "G Pro X Superlight"
        ]
    );
    assert_eq!(model.lines().count(), 5);
}

/// Builds every layout, along the bottom and on a side Dock, dark and light, with
/// the real renderer on windows off the screen. With `MUELLE_ACCESSORIES_SHOT`
/// set they stay a moment to be captured.
#[test]
#[ignore = "native: creates windows"]
fn native_accessory_cards_draw_every_layout() -> Result<()> {
    // SAFETY: The queue is this test thread's own.
    let _queue = unsafe {
        CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })?
    };
    let gfx = Gfx::new()?;
    let icon = 72.0;
    let mut cards = Vec::new();
    for (column, light) in [false, true].into_iter().enumerate() {
        for count in 1..=DEVICES.len() {
            let model = Model::new(&connected(count));
            let model = model.ok_or_else(|| anyhow::anyhow!("no model"))?;
            for (place, edge) in [(0, DockEdge::Bottom), (510, DockEdge::Left)] {
                let sizes = Sizes::default();
                let length: f32 = card_spans(&[DockWidget::Accessories], icon, edge, sizes)
                    .map(|(_, _, length)| length)
                    .sum();
                let compact = edge.is_vertical();
                let (width, height) = if compact {
                    (icon, length)
                } else {
                    (length, icon)
                };
                let left = OFF_SCREEN + 40 + column as i32 * 640 + place;
                let top = 40 + (count as i32 - 1) * 150;
                let key = Key {
                    placement: Placement {
                        bounds: RECT {
                            left,
                            top,
                            right: left + width as i32,
                            bottom: top + height as i32,
                        },
                        compact,
                    },
                    screen: RECT {
                        left: OFF_SCREEN,
                        top: 0,
                        right: OFF_SCREEN + 2000,
                        bottom: 1400,
                    },
                    look: Look {
                        material: Material::Standard,
                        light,
                        glass: Glass::Blurred,
                    },
                    scale: 1.5,
                    revision: 0,
                    language: muelle_config::Language::Es,
                    temperature_unit: Default::default(),
                    style: Default::default(),
                };
                cards.push(Card::new(&gfx, key, &AccessoriesFace(&model))?);
            }
        }
    }
    assert_eq!(cards.len(), 20);

    if std::env::var_os("MUELLE_ACCESSORIES_SHOT").is_some() {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(6);
        while std::time::Instant::now() < until {
            let mut msg = MSG::default();
            // SAFETY: Pumps this thread's own queue; the compositor commits on it.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
    }
    Ok(())
}
