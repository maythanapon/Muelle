//! Keeps the date on the desktop (`crate::desktop_date`) as chosen in Settings.

use anyhow::Result;
use muelle_config::{Config, DesktopDatePlace, Language};
use muelle_shell::{
    desktop_date::needs_sample,
    system::{self, Monitor},
};
use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};

use super::{App, MenuItem, MenuRequest, MenuTarget, Outside};
use crate::{
    desktop_date::{Event, Widget},
    menu,
    shell_work::SettingsPage,
};

const CUSTOMIZE: u32 = 1;
const LOCK: u32 = 2;
const HIDE: u32 = 3;

/// The date's window has something for the app.
pub fn desktop_date_event(event: Event) {
    super::with_app_then("fecha del escritorio", |app| app.desktop_date_event(event));
}

/// Whether nothing but the date on the desktop differs.
pub(super) fn only_date_changed(old: &Config, new: &Config) -> bool {
    let mut same = old.clone();
    same.desktop_date.clone_from(&new.desktop_date);
    same.desktop_date_place.clone_from(&new.desktop_date_place);
    same == *new
}

/// Customize, keep in place, hide.
fn texts() -> [&'static str; 3] {
    match crate::strings::language() {
        Language::Ar => ["تخصيص…", "تثبيت في مكانه", "إخفاء"],
        Language::Bn => ["কাস্টমাইজ করুন…", "জায়গায় স্থির রাখুন", "লুকান"],
        Language::De => ["Anpassen…", "Position sperren", "Ausblenden"],
        Language::Es => ["Personalizar…", "Fijar en su sitio", "Ocultar"],
        Language::Fa => ["سفارشی‌سازی…", "ثابت در جای خود", "پنهان کردن"],
        Language::Fr => ["Personnaliser…", "Verrouiller la position", "Masquer"],
        Language::Hi => ["अनुकूलित करें…", "जगह पर स्थिर रखें", "छिपाएँ"],
        Language::It => ["Personalizza…", "Blocca posizione", "Nascondi"],
        Language::Ko => ["사용자 지정…", "위치 고정", "숨기기"],
        Language::Pt => ["Personalizar…", "Fixar no lugar", "Ocultar"],
        Language::Ru => ["Настроить…", "Закрепить на месте", "Скрыть"],
        Language::Tr => ["Özelleştir…", "Yerinde sabitle", "Gizle"],
        Language::Zh => ["自定义…", "固定位置", "隐藏"],
        Language::ZhTw => ["自訂…", "固定位置", "隱藏"],
        Language::En | Language::Auto => ["Customize…", "Lock in place", "Hide"],
        Language::Vi => ["Tùy chỉnh..", "Khóa vị trí", "Ẩn"],
    }
}

fn display(place: &DesktopDatePlace) -> Option<Monitor> {
    place
        .monitor
        .as_ref()
        .and_then(|id| {
            system::displays::connected()
                .into_iter()
                .find(|display| display.id == *id)
                .map(|display| display.monitor)
        })
        // Its display is unplugged: the primary one, until it is back.
        .or_else(system::primary_monitor)
}

impl App {
    /// Shows, redraws or takes away the date, as the settings say.
    pub(super) fn sync_desktop_date(&mut self) {
        if let Err(error) = self.try_sync_desktop_date() {
            self.desktop_date = None;
            crate::recovery::graphics_error(&error);
            muelle_shell::log::line(&format!("fecha del escritorio: {error:#}"));
        }
    }

    fn try_sync_desktop_date(&mut self) -> Result<()> {
        let settings = &self.config.desktop_date;
        if !settings.enabled {
            self.desktop_date = None;
            return Ok(());
        }
        let place = &self.config.desktop_date_place;
        let Some(monitor) = display(place) else {
            return Ok(());
        };
        if self
            .desktop_date
            .as_ref()
            .is_some_and(|widget| !widget.serves(settings))
        {
            self.desktop_date = None;
        }
        let fresh = self.desktop_date.is_none();
        let widget = match &mut self.desktop_date {
            Some(widget) => widget,
            empty => empty.insert(Widget::new(&self.gfx, settings.locked)?),
        };
        widget.show(&self.gfx, settings, place, &monitor, monitor.scale)?;
        if fresh && needs_sample(settings) {
            let _ = widget.wallpaper_changed();
            widget.read_wallpaper(&monitor);
        }
        Ok(())
    }

    /// The settings of the date, or only its place, changed.
    pub(super) fn desktop_date_changed(&mut self) {
        self.sync_desktop_date();
        self.sample_desktop_date();
    }

    fn sample_desktop_date(&mut self) {
        if let Some(widget) = &self.desktop_date
            && needs_sample(&self.config.desktop_date)
            && let Some(monitor) = display(&self.config.desktop_date_place)
        {
            widget.read_wallpaper(&monitor);
        }
    }

    /// Another window is in front.
    pub(super) fn settle_desktop_date(&self) {
        if let Some(widget) = &self.desktop_date {
            widget.settle();
        }
    }

    fn desktop_date_event(&mut self, event: Event) -> Result<Option<Outside>> {
        match event {
            Event::Tick => {
                self.sync_desktop_date();
                if self
                    .desktop_date
                    .as_mut()
                    .is_some_and(Widget::wallpaper_changed)
                {
                    self.sample_desktop_date();
                }
            }
            Event::Settings => self.sync_desktop_date(),
            Event::Wallpaper => self.sample_desktop_date(),
            Event::Sampled => {
                if let Some(widget) = &mut self.desktop_date {
                    widget.take_sample();
                }
                self.sync_desktop_date();
            }
            Event::Moved => self.keep_desktop_date_place()?,
            Event::Menu => return Ok(self.desktop_date_menu()),
        }
        Ok(None)
    }

    fn keep_desktop_date_place(&mut self) -> Result<()> {
        let align = self.config.desktop_date.align;
        let Some((place, _)) = self
            .desktop_date
            .as_ref()
            .and_then(|widget| widget.dropped(align))
        else {
            return Ok(());
        };
        self.config.desktop_date_place = place;
        self.desktop_date_changed();
        let place = serde_json::to_value(&self.config.desktop_date_place)?;
        muelle_config::update_preferences(
            &muelle_config::default_path(),
            serde_json::Map::from_iter([("desktopDatePlace".to_owned(), place)]),
        )?;
        Ok(())
    }

    fn desktop_date_menu(&self) -> Option<Outside> {
        self.desktop_date.as_ref()?;
        let mut anchor = POINT::default();
        // SAFETY: A valid output.
        unsafe { GetCursorPos(&mut anchor) }.ok()?;
        let [customize, lock, hide] = texts();
        Some(Outside::Menu(MenuRequest {
            gfx: self.gfx.clone(),
            target: MenuTarget::DesktopDate,
            items: vec![
                MenuItem::action(CUSTOMIZE, customize),
                MenuItem::action(LOCK, lock),
                MenuItem::Separator,
                MenuItem::action(HIDE, hide),
            ],
            anchor,
            placement: menu::Placement::Below,
            look: crate::appearance::current(),
        }))
    }

    pub(super) fn desktop_date_command(
        &mut self,
        command: u32,
        point: POINT,
    ) -> Result<Option<Outside>> {
        match command {
            CUSTOMIZE => {
                return Ok(Some(Outside::OpenSettings {
                    page: SettingsPage::Desktop,
                    point,
                }));
            }
            LOCK => self.config.desktop_date.locked = true,
            HIDE => self.config.desktop_date.enabled = false,
            _ => return Ok(None),
        }
        self.sync_desktop_date();
        let date = serde_json::to_value(&self.config.desktop_date)?;
        muelle_config::update_preferences(
            &muelle_config::default_path(),
            serde_json::Map::from_iter([("desktopDate".to_owned(), date)]),
        )?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slider_of_the_date_leaves_the_rest_alone() {
        let old = Config::default();
        let mut new = old.clone();
        new.desktop_date.size = 180;
        new.desktop_date_place.x = 10;
        assert!(only_date_changed(&old, &new));
        new.icon_size += 1;
        assert!(!only_date_changed(&old, &new));
    }
}
