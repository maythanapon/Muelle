//! The logo behind a link in the description ("a mascot of the logo of
//! example.com"). The AI has no tools to look for it, and would make one up:
//! Muelle asks that site, and only it, for the icon it declares, and hands it
//! over as a picture decoded here, never the site's own bytes.

use std::{io::Read, net::IpAddr, time::Duration};

use muelle_shell::imagery;
use reqwest::{Url, blocking::Client};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

const MAX_PAGE: u64 = 1024 * 1024;
const MAX_PICTURE: u64 = 4 * 1024 * 1024;
const MAX_PIXELS: u64 = 4096 * 4096;
/// Enough to see its strokes.
const SIDE: u32 = 512;
/// Smaller than this says nothing about its shape.
const MIN_SIDE: u32 = 32;
/// Pictures tried before giving up.
const TRIES: usize = 6;

/// The site or picture `text` names, as `https://a.dev/x`, `www.a.dev` or
/// `a.dev`.
pub fn link(text: &str) -> Option<Url> {
    text.split_whitespace().find_map(|word| {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '/');
        let (scheme, rest) = word.split_once("://").unwrap_or(("", word));
        if !matches!(scheme, "" | "http" | "https") {
            return None;
        }
        let url = Url::parse(&format!("https://{rest}")).ok()?;
        let host = url.host_str()?;
        let end = host.rsplit_once('.')?.1;
        // "3.5" or "etc." is not a site; a name without a scheme is one only
        // when it is written like one.
        let site = end.len() >= 2 && end.chars().all(|c| c.is_ascii_alphabetic());
        let written = !scheme.is_empty() || rest.starts_with(|c: char| c.is_ascii_alphanumeric());
        (site && written && host.parse::<IpAddr>().is_err()).then_some(url)
    })
}

/// The logo at `url` as a PNG: the picture itself, or the icon of its page.
pub fn fetch(url: &Url) -> Option<Vec<u8>> {
    let client = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::limited(5))
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .user_agent("Mozilla/5.0 (compatible; Muelle)")
        .build()
        .ok()?;
    // SAFETY: Balanced below, once every COM object is released.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let found = look(&client, url);
    if com.is_ok() {
        // SAFETY: Balances the successful initialization above.
        unsafe { CoUninitialize() };
    }
    found
}

fn look(client: &Client, url: &Url) -> Option<Vec<u8>> {
    let (page, bytes) = get(client, url.clone(), MAX_PICTURE)?;
    if let Some(png) = picture(&bytes) {
        return Some(png);
    }
    let html = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_PAGE as usize)]);
    icons(&html, &page)
        .into_iter()
        .take(TRIES)
        .find_map(|icon| picture(&get(client, icon, MAX_PICTURE)?.1))
}

fn get(client: &Client, url: Url, most: u64) -> Option<(Url, Vec<u8>)> {
    let response = client.get(url).send().ok()?.error_for_status().ok()?;
    let from = response.url().clone();
    let mut bytes = Vec::new();
    response.take(most).read_to_end(&mut bytes).ok()?;
    Some((from, bytes))
}

fn picture(bytes: &[u8]) -> Option<Vec<u8>> {
    let (frame, width, height) = imagery::largest_frame(bytes)?;
    if width.min(height) < MIN_SIDE {
        return None;
    }
    crate::png(imagery::decode_frame(bytes, frame, SIDE, MAX_PIXELS)?)
}

/// The icons a page declares, the most detailed first. Drawings (SVG) are left
/// out, as Windows cannot decode them: pages declare a picture beside them.
fn icons(html: &str, page: &Url) -> Vec<Url> {
    let mut found: Vec<(u32, Url)> = Vec::new();
    for tag in html.split('<').filter(|tag| {
        tag.get(..5)
            .is_some_and(|name| name.eq_ignore_ascii_case("link "))
    }) {
        let tag = tag.split('>').next().unwrap_or_default();
        let rel = attribute(tag, "rel").unwrap_or_default().to_lowercase();
        let href = attribute(tag, "href").unwrap_or_default();
        let touch = rel.starts_with("apple-touch-icon");
        if !(touch || rel.split_whitespace().any(|word| word == "icon"))
            || href.to_lowercase().contains(".svg")
        {
            continue;
        }
        let size = attribute(tag, "sizes")
            .and_then(|sizes| {
                sizes
                    .split_whitespace()
                    .filter_map(|size| size.to_lowercase().split_once('x')?.0.parse().ok())
                    .max()
            })
            .unwrap_or(if touch { 180 } else { 16 });
        if let Ok(icon) = page.join(&href.replace("&amp;", "&")) {
            found.push((size, icon));
        }
    }
    // Stable: between equals, the page's order.
    found.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    found
        .into_iter()
        .map(|(_, icon)| icon)
        // Where browsers look when the page says nothing.
        .chain(
            ["/apple-touch-icon.png", "/favicon.ico"]
                .map(|at| page.join(at))
                .into_iter()
                .flatten(),
        )
        .collect()
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    while let Some((before, after)) = rest.split_once('=') {
        let after = after.trim_start();
        let (value, next) = match after.chars().next()? {
            quote @ ('"' | '\'') => after[1..].split_once(quote)?,
            _ => after.split_once(char::is_whitespace).unwrap_or((after, "")),
        };
        if before
            .split_whitespace()
            .last()
            .is_some_and(|word| word.eq_ignore_ascii_case(name))
        {
            return Some(value);
        }
        rest = next;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_written_as_a_site_is_a_link() {
        let site = |text| link(text).map(|url| url.to_string());
        let openvid = Some("https://openvid.dev/".to_owned());
        assert_eq!(site("una mascota del logo de https://openvid.dev"), openvid);
        assert_eq!(site("the logo of openvid.dev, but a cat"), openvid);
        assert_eq!(site("(http://openvid.dev)."), openvid);
        assert_eq!(
            site("como www.a.dev/logo.png"),
            Some("https://www.a.dev/logo.png".into())
        );
        for text in [
            "a penguin with a red scarf",
            "un gato... con gafas",
            "3.5 ojos",
            "https://127.0.0.1/x",
            "http://localhost:8080",
            "file://c.dev/x",
        ] {
            assert_eq!(site(text), None, "{text}");
        }
    }

    #[test]
    fn the_most_detailed_icon_comes_first() -> Result<(), Box<dyn std::error::Error>> {
        let page = Url::parse("https://a.dev/en")?;
        let html = r#"<LINK rel="stylesheet" href="/x.css"><link rel="icon" href="/i.svg" sizes="any">
            <link rel='shortcut icon' href=/f.ico><link href="t.png" rel="apple-touch-icon">
            <link rel="icon" sizes="16x16 512x512" href="https://cdn.dev/big.png?a=1&amp;b=2"/><link"#;
        let found: Vec<_> = icons(html, &page).iter().map(Url::to_string).collect();
        assert_eq!(
            found,
            [
                "https://cdn.dev/big.png?a=1&b=2",
                "https://a.dev/t.png",
                "https://a.dev/f.ico",
                "https://a.dev/apple-touch-icon.png",
                "https://a.dev/favicon.ico",
            ]
        );
        Ok(())
    }

    #[test]
    #[ignore = "Asks real sites for their logo"]
    fn real_sites_give_their_logo() {
        for site in ["openvid.dev", "https://github.com", "muelle.crafter.run"] {
            let png = link(site).and_then(|url| fetch(&url));
            println!("{site} {:?}", png.as_ref().map(Vec::len));
            assert!(png.is_some_and(|png| png.starts_with(b"\x89PNG")), "{site}");
        }
    }
}
