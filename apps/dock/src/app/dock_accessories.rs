//! The accessories' reader for the Dock, and the life of its card (issue
//! #339).
//!
//! One reader serves the menu bar, this card and the status card, so showing
//! the charge twice asks the accessories once. With none of them shown there
//! is no reader and nothing runs.

use std::sync::Arc;

use anyhow::Result;
use muelle_config::DockWidget;
use muelle_shell::accessories::{Snapshot, State as ReaderState};
use windows::Win32::{
    Foundation::{HWND, POINT},
    UI::WindowsAndMessaging::{KillTimer, SetTimer},
};

use crate::{
    accessories::Monitor,
    dock_accessories::{AccessoriesFace, Model},
    menu,
    menubar::accessory_readings,
    shell_work::SettingsPage,
    strings,
    weather::{Card, Key, event},
};

use super::{
    App, DOCK_ACCESSORIES_TIMER, HIDE_DELAY_MS, HIDE_TIMER, MenuItem, MenuRequest, MenuTarget,
    Outside, STATUS_ACCESSORIES_CHANGED,
};

const CMD_SETTINGS: u32 = 1;
const CMD_HIDE: u32 = 2;
/// How long after the reader failed to try again.
const RETRY_MS: u32 = 60_000;

#[derive(Default)]
pub(super) struct State {
    /// Only while the menu bar has none to share.
    pub(super) monitor: Option<Monitor>,
    /// Whether the reader was told that someone can see its readings.
    watched: bool,
    /// What the card shows; none while no accessory tells its charge.
    model: Option<Model>,
    /// Counts the changes of `model`, for the card's `Key`.
    revision: u64,
    pub(super) card: Option<Card>,
    pub(super) hovering: bool,
}

impl App {
    /// Whether the card has anything to show; without it, no space is kept.
    pub(super) fn dock_accessories_active(&self) -> bool {
        self.config.dock_accessories && self.dock_accessories.model.is_some()
    }

    pub(super) fn dock_accessories_model(&self) -> Option<(u64, &Model)> {
        let state = &self.dock_accessories;
        Some((state.revision, state.model.as_ref()?))
    }

    /// The status card tells the charge only without a card of its own for it.
    fn status_wants_accessories(&self) -> bool {
        self.config.dock_status && self.config.accessory_battery && !self.config.dock_accessories
    }

    fn accessories_watched(&self) -> bool {
        // This card shows only once there is a reading, so it cannot wait to
        // be on screen to ask for one.
        (self.config.dock_accessories && self.cards_awake())
            || (self.status_wants_accessories() && self.dock_status_shows())
    }

    /// Reads the charge for both cards: from the menu bar's reader if it has
    /// one, else from the Dock's own.
    pub(super) fn sync_dock_accessories(&mut self) {
        let snapshot = self.dock_accessories_snapshot();
        let status = if self.status_wants_accessories() {
            // One without a figure has nothing to say.
            accessory_readings(&snapshot)
                .map(|reading| reading.and_then(|it| Some((it.kind, it.percent?))))
        } else {
            [None; 3]
        };
        self.set_status_accessories(status);

        let on = self.config.dock_accessories;
        // Starting again after sleep, the card waits for the new reading
        // instead of leaving the Dock and coming back.
        if on && snapshot.state == ReaderState::Loading {
            return;
        }
        let model = on.then(|| Model::new(&snapshot)).flatten();
        if model == self.dock_accessories.model {
            return;
        }
        let appeared = model.is_some() != self.dock_accessories.model.is_some();
        self.dock_accessories.model = model;
        self.dock_accessories.revision = self.dock_accessories.revision.wrapping_add(1);
        if appeared {
            // The run of cards changes length; a drag holds it as it was.
            self.clock.drag = None;
            if let Err(error) = self.refresh_dock() {
                muelle_shell::log::line(&format!("tarjeta de accesorios: {error:#}"));
            }
        } else {
            self.sync_dock_accessories_card();
        }
    }

    fn dock_accessories_snapshot(&mut self) -> Arc<Snapshot> {
        let wanted = self.config.dock_accessories || self.status_wants_accessories();
        let watched = self.accessories_watched();
        self.dock_accessories.watched = watched;
        if let Some(bar) = self
            .menubar
            .as_mut()
            .filter(|_| self.config.accessory_battery)
        {
            self.dock_accessories.monitor = None;
            return bar.share_accessories(watched);
        }
        if !wanted {
            self.dock_accessories.monitor = None;
            return Arc::default();
        }
        if let Some(monitor) = &self.dock_accessories.monitor {
            monitor.set_visible(watched);
        } else {
            self.dock_accessories.monitor =
                Monitor::new(self.input.0 as isize, STATUS_ACCESSORIES_CHANGED, watched)
                    .inspect_err(|error| {
                        muelle_shell::log::line(&format!("accesorios del dock: {error:#}"));
                    })
                    .ok();
        }
        let snapshot = self
            .dock_accessories
            .monitor
            .as_ref()
            .map(Monitor::snapshot);
        let snapshot = snapshot.unwrap_or_default();
        if snapshot.state == ReaderState::Unavailable {
            // SAFETY: A one-shot timer on our own window.
            unsafe {
                SetTimer(Some(self.input), DOCK_ACCESSORIES_TIMER, RETRY_MS, None);
            }
        }
        snapshot
    }

    /// Reads only while someone can see it.
    pub(super) fn watch_dock_accessories(&mut self) {
        let watched = self.accessories_watched();
        if self.dock_accessories.watched == watched {
            return;
        }
        self.dock_accessories.watched = watched;
        if let Some(monitor) = &self.dock_accessories.monitor {
            monitor.set_visible(watched);
        } else if let Some(bar) = &mut self.menubar {
            bar.share_accessories(watched);
        }
    }

    /// Starts its reader again: it failed, or the computer slept.
    pub(super) fn restart_dock_accessories(&mut self) -> Result<()> {
        // SAFETY: A timer on our own window.
        unsafe {
            let _ = KillTimer(Some(self.input), DOCK_ACCESSORIES_TIMER);
        }
        if self.dock_accessories.monitor.take().is_some() {
            self.sync_dock_accessories();
        }
        Ok(())
    }

    /// Draws, moves or removes the card, as the Dock is now.
    pub(super) fn sync_dock_accessories_card(&mut self) {
        self.sync_main_accessories();
        self.sync_mirror_card(DockWidget::Accessories);
        self.watch_dock_accessories();
    }

    fn sync_main_accessories(&mut self) {
        let shown = self.dock_accessories_active() && self.cards_allowed();
        let key = self
            .stage
            .as_ref()
            .filter(|_| shown)
            .and_then(|stage| {
                Some(Key {
                    placement: stage.places.get(DockWidget::Accessories)?,
                    screen: stage.key.screen,
                    look: stage.key.look,
                    scale: stage.scale,
                    revision: self.dock_accessories.revision,
                    language: strings::language(),
                    temperature_unit: self.config.weather_temperature_unit,
                    style: muelle_config::WeatherStyle::Glass,
                })
            })
            .filter(|key| key.visible_bounds().is_some());
        let state = &mut self.dock_accessories;
        let (Some(key), Some(model)) = (key, &state.model) else {
            return self.suspend_dock_accessories();
        };
        let face = AccessoriesFace(model);
        let moved = state
            .card
            .as_ref()
            .is_some_and(|card| card.key.same_surface(key));
        let result = match &mut state.card {
            Some(card) if moved => card.reposition(key),
            Some(card) => card.update(&self.gfx, key, &face),
            None => Card::new(&self.gfx, key, &face).map(|card| state.card = Some(card)),
        };
        if let Err(error) = result {
            self.suspend_dock_accessories();
            crate::recovery::graphics_error(&error);
            muelle_shell::log::line(&format!("tarjeta de accesorios: {error:#}"));
            return;
        }
        if !moved {
            self.queue_weather_graphics_trim();
        }
    }

    fn suspend_dock_accessories(&mut self) {
        if self.dock_accessories.card.take().is_some() {
            self.queue_weather_graphics_trim();
        }
        self.clock.drag = self
            .clock
            .drag
            .take()
            .filter(|drag| drag.widget != DockWidget::Accessories);
        if std::mem::take(&mut self.dock_accessories.hovering) && self.config.hides_automatically()
        {
            // SAFETY: A one-shot timer on our own window.
            unsafe {
                SetTimer(Some(self.input), HIDE_TIMER, HIDE_DELAY_MS, None);
            }
        }
    }

    pub(super) fn dock_accessories_after_menu(&mut self, pointer: HWND) {
        self.dock_accessories.hovering = self
            .dock_accessories
            .card
            .as_ref()
            .is_some_and(|card| card.track_after_menu(pointer == card.hwnd()));
    }

    pub(super) fn refresh_dock_accessories_backdrops(&self) -> Result<()> {
        if let Some(card) = &self.dock_accessories.card {
            card.refresh_backdrops(&self.gfx)?;
        }
        Ok(())
    }

    /// The card's window told something other than a drag.
    pub(super) fn dock_accessories_card_event(&mut self, ev: usize) -> Result<Option<Outside>> {
        if ev == event::WHEEL_UP || ev == event::WHEEL_DOWN {
            return Ok(None);
        }
        if ev <= event::ENTER {
            self.dock_accessories.hovering = ev == event::ENTER;
            self.card_hover(ev == event::ENTER)?;
            return Ok(None);
        }
        if self.drag.is_some() || self.drag_over || self.switching {
            return Ok(None);
        }
        if ev == event::CLICK {
            // Where Windows lists them.
            return Ok(Some(Outside::Open("ms-settings:bluetooth".into())));
        }
        let Some(card) = self.site_card(DockWidget::Accessories) else {
            return Ok(None);
        };
        let (bounds, look) = (card.key.placement.bounds, card.key.look);
        let text = strings::text();
        let mut items = vec![MenuItem::Header(text.accessories_title.to_owned())];
        // Whole names, and those the card had no room for.
        items.extend(self.dock_accessories.model.iter().flat_map(|model| {
            model.lines().map(|line| MenuItem::Action {
                command: 0,
                label: line.replace('&', "&&"),
                checked: false,
                enabled: false,
                icon: None,
            })
        }));
        items.extend([
            MenuItem::Separator,
            MenuItem::action(CMD_SETTINGS, text.settings),
            MenuItem::Separator,
            MenuItem::action(CMD_HIDE, text.remove_from_dock),
        ]);
        Ok(Some(Outside::Menu(MenuRequest {
            gfx: self.gfx.clone(),
            target: MenuTarget::Accessories,
            items,
            anchor: POINT {
                x: (bounds.left + bounds.right) / 2,
                y: bounds.top,
            },
            placement: self
                .site_stage()
                .map_or(menu::Placement::Above, super::Stage::menu_placement),
            look,
        })))
    }

    pub(super) fn dock_accessories_command(
        &mut self,
        command: u32,
        point: POINT,
    ) -> Result<Option<Outside>> {
        match command {
            CMD_SETTINGS => {
                return Ok(Some(Outside::OpenSettings {
                    page: SettingsPage::Any,
                    point,
                }));
            }
            CMD_HIDE => {
                muelle_config::update_preferences(
                    &muelle_config::default_path(),
                    serde_json::Map::from_iter([("dockAccessories".to_owned(), false.into())]),
                )?;
                self.config.dock_accessories = false;
                // Drops the card, and the reader if nothing else uses it.
                self.sync_dock_accessories();
                self.hide_if_unused()?;
            }
            _ => {}
        }
        Ok(None)
    }
}
