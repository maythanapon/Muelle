//! Downloading a feed: HTTPS only, bounded in time, size and redirects.
//! Errors never carry the link (reqwest's own messages do, so they are
//! dropped here).

use crate::ics::Error;
use reqwest::Url;

/// Something that downloads a feed; tests use a fake.
pub trait Fetch {
    /// # Errors
    /// `Download`, `Http` or `Limit`, naming the stage only.
    fn get(&self, url: &Url) -> Result<Vec<u8>, Error>;
}

pub const MAX_BYTES: u64 = 10 * 1024 * 1024;
const TIMEOUT_SECONDS: u64 = 30;
const MAX_REDIRECTS: usize = 5;

/// A feed link as it will be fetched: `webcal://` becomes `https://`;
/// anything but HTTPS, or a link with a user name or password, is refused.
///
/// # Errors
/// `Download("link")`.
pub fn feed_url(raw: &str) -> Result<Url, Error> {
    const BAD: Error = Error::Download("link");
    let raw = raw.trim();
    let raw = match raw.get(..9) {
        Some(scheme) if scheme.eq_ignore_ascii_case("webcal://") => {
            format!("https://{}", &raw[9..])
        }
        _ => raw.to_owned(),
    };
    let url = Url::parse(&raw).map_err(|_| BAD)?;
    let safe = url.scheme() == "https"
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none();
    if safe { Ok(url) } else { Err(BAD) }
}

/// The real downloader.
pub struct Http {
    client: reqwest::blocking::Client,
}

impl Http {
    /// # Errors
    /// When the HTTP client cannot be built.
    pub fn new() -> Result<Self, Error> {
        use reqwest::redirect::Policy;
        let redirects = Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if attempt.url().scheme() != "https" {
                attempt.error("redirect away from https")
            } else {
                attempt.follow()
            }
        });
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(TIMEOUT_SECONDS))
            .redirect(redirects)
            .user_agent("Muelle calendar")
            .https_only(true)
            .build()
            .map_err(|_| Error::Download("client"))?;
        Ok(Self { client })
    }
}

impl Fetch for Http {
    fn get(&self, url: &Url) -> Result<Vec<u8>, Error> {
        use std::io::Read;
        let response = self.client.get(url.clone()).send().map_err(|error| {
            Error::Download(if error.is_timeout() {
                "timeout"
            } else if error.is_redirect() {
                "redirect"
            } else {
                "network"
            })
        })?;
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Http(status.as_u16()));
        }
        let mut body = Vec::new();
        response
            .take(MAX_BYTES + 1)
            .read_to_end(&mut body)
            .map_err(|_| Error::Download("network"))?;
        if body.len() as u64 > MAX_BYTES {
            return Err(Error::Limit("size"));
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webcal_becomes_https() {
        assert_eq!(
            feed_url(" webcal://example.invalid/a.ics ")
                .unwrap()
                .as_str(),
            "https://example.invalid/a.ics"
        );
        assert_eq!(
            feed_url("WEBCAL://example.invalid/b").unwrap().scheme(),
            "https"
        );
    }

    #[test]
    fn http_and_credentials_rejected() {
        for bad in [
            "http://example.invalid/a.ics",
            "file:///c:/test.ics",
            "https://user:pass@example.invalid/a.ics",
            "https://user@example.invalid/a.ics",
            "not a link",
            "",
        ] {
            assert_eq!(feed_url(bad), Err(Error::Download("link")), "{bad}");
        }
    }

    #[test]
    fn error_text_has_no_url() {
        let message = feed_url("http://secret-host.invalid/x")
            .unwrap_err()
            .to_string();
        assert!(!message.contains("secret-host"));
    }

    /// Network: the public Thailand holidays feed the gadget ships with.
    #[test]
    #[ignore = "Downloads a public feed"]
    fn live_public_holiday_feed() {
        let url = feed_url(
            "https://calendar.google.com/calendar/ical/th.th%23holiday%40group.v.calendar.google.com/public/basic.ics",
        )
        .unwrap();
        let body = Http::new().unwrap().get(&url).unwrap();
        let calendar = crate::ics::parse(&body).unwrap();
        let today = chrono::Utc::now().date_naive();
        let events = crate::expand::expand(
            &calendar,
            "th",
            crate::expand::Window::around(today),
            &|wall| (wall - chrono::Duration::hours(7)).and_utc(),
        )
        .unwrap();
        assert!(events.len() > 10, "{}", events.len());
    }
}
