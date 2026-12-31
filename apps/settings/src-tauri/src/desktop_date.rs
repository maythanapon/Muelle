//! The preview and the font of the date on the desktop.

use muelle_config::DesktopDate;
use muelle_shell::desktop_date::{self as date, Words, font};
use serde::Serialize;
use std::path::Path;

#[derive(Serialize)]
pub struct Preview {
    words: Words,
    /// "#rrggbb", as the Dock would choose it.
    color: String,
    /// Whether that color is light, and so its shadow dark.
    light: bool,
}

/// What the date says now and its color, with the text over `area` (left,
/// top, right, bottom, 0 to 1) of a display of `aspect`.
#[tauri::command]
pub async fn desktop_date_preview(
    window: tauri::WebviewWindow,
    settings: DesktopDate,
    aspect: f32,
    area: [f32; 4],
) -> Result<Preview, String> {
    let hwnd = window
        .hwnd()
        .map(|hwnd| hwnd.0 as isize)
        .unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        let settings = settings.sanitized();
        let sample = (date::needs_sample(&settings) && aspect.is_finite() && aspect > 0.1)
            .then(|| date::sample(hwnd, aspect, area));
        let color = date::choose(&settings, sample);
        let [r, g, b] = color;
        Preview {
            words: date::words(&settings),
            color: format!("#{r:02x}{g:02x}{b:02x}"),
            light: date::is_light(color),
        }
    })
    .await
    .map_err(|error| error.to_string())
}

/// Asks for a font and keeps a copy of it, whose path it returns; `None` if
/// the user cancels. One that cannot be used is refused with its code.
#[tauri::command]
pub async fn pick_date_font(
    window: tauri::WebviewWindow,
    current: Option<String>,
    fonts: String,
) -> Result<Option<String>, String> {
    let owner = window
        .hwnd()
        .map(|hwnd| hwnd.0 as isize)
        .unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(picked) = muelle_shell::folder::pick_font(owner, &fonts) else {
            return Ok(None);
        };
        font::import(Path::new(&picked), current.as_deref().map(Path::new))
            .map(|copy| Some(copy.to_string_lossy().into_owned()))
            .map_err(|problem| problem.code().to_owned())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[derive(Serialize)]
pub struct Fonts {
    display: String,
    text: String,
    /// The user's own; `None` if it cannot be read.
    own: Option<String>,
}

/// The fonts of the preview, as data URIs.
#[tauri::command]
pub async fn date_fonts(file: Option<String>) -> Result<Fonts, String> {
    tauri::async_runtime::spawn_blocking(move || Fonts {
        display: data_uri(font::DISPLAY, "woff2"),
        text: data_uri(font::TEXT, "woff2"),
        own: file
            .and_then(|file| font::read(Path::new(&file)).ok())
            .map(|(bytes, kind)| data_uri(&bytes, kind)),
    })
    .await
    .map_err(|error| error.to_string())
}

fn data_uri(bytes: &[u8], kind: &str) -> String {
    use base64::Engine;
    format!(
        "data:font/{kind};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}
