//! A small RFC 5545 reader: unfolds lines, splits names, parameters and
//! values, and nests components. Nothing it reports carries feed text.

use std::fmt;

/// What went wrong, by stage only: never a link, never feed content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No `BEGIN:VCALENDAR` ... `END:VCALENDAR`.
    Envelope,
    Syntax(&'static str),
    Limit(&'static str),
    /// A TZID that is neither in the feed nor a known zone.
    Zone,
    Download(&'static str),
    Http(u16),
    Io,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Envelope => f.write_str("not a calendar"),
            Self::Syntax(what) => write!(f, "unreadable calendar ({what})"),
            Self::Limit(what) => write!(f, "too large ({what})"),
            Self::Zone => f.write_str("unknown time zone"),
            Self::Download(what) => write!(f, "download failed ({what})"),
            Self::Http(code) => write!(f, "HTTP {code}"),
            Self::Io => f.write_str("file error"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    /// Upper case.
    pub name: String,
    /// Keys upper case, values without their quotes.
    pub params: Vec<(String, String)>,
    pub value: String,
}

impl Property {
    #[must_use]
    pub fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    /// The value as TEXT: `\\`, `\,`, `\;` and `\n` unescaped.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.value.len());
        let mut chars = self.value.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            }
        }
        out
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Component {
    /// Upper case: `VCALENDAR`, `VEVENT`, `VTIMEZONE`, `STANDARD`...
    pub name: String,
    pub props: Vec<Property>,
    pub children: Vec<Component>,
}

impl Component {
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Property> {
        self.props.iter().find(|p| p.name == name)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Property> + 'a {
        self.props.iter().filter(move |p| p.name == name)
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Component> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }
}

/// Reads a whole feed and returns its `VCALENDAR`.
///
/// # Errors
/// `Envelope` without a complete `VCALENDAR`, `Syntax` for broken nesting.
pub fn parse(bytes: &[u8]) -> Result<Component, Error> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let mut stack: Vec<Component> = Vec::new();
    let mut calendar = None;
    for line in unfold(bytes) {
        // Folds were joined on bytes, so a character split by a fold is whole again.
        let line = String::from_utf8_lossy(&line);
        if line.trim().is_empty() {
            continue;
        }
        // Outside any component this is not a calendar at all (an HTML page).
        let property = content_line(&line).map_err(|error| {
            if stack.is_empty() {
                Error::Envelope
            } else {
                error
            }
        })?;
        match property.name.as_str() {
            "BEGIN" => stack.push(Component {
                name: property.value.trim().to_ascii_uppercase(),
                ..Component::default()
            }),
            "END" => {
                let Some(done) = stack.pop() else {
                    return Err(Error::Syntax("END without BEGIN"));
                };
                if !done.name.eq_ignore_ascii_case(property.value.trim()) {
                    return Err(Error::Syntax("mismatched END"));
                }
                match stack.last_mut() {
                    Some(parent) => parent.children.push(done),
                    None if done.name == "VCALENDAR" => {
                        calendar = Some(done);
                        break;
                    }
                    None => return Err(Error::Envelope),
                }
            }
            _ => match stack.last_mut() {
                Some(current) => current.props.push(property),
                None => return Err(Error::Envelope),
            },
        }
    }
    calendar.ok_or(Error::Envelope)
}

/// Logical lines: a CRLF or LF followed by a space or tab continues the line.
fn unfold(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut lines: Vec<Vec<u8>> = Vec::new();
    for raw in bytes.split(|&b| b == b'\n') {
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        match (raw.first(), lines.last_mut()) {
            (Some(b' ' | b'\t'), Some(last)) => last.extend_from_slice(&raw[1..]),
            _ => lines.push(raw.to_vec()),
        }
    }
    lines
}

/// `NAME;PARAM=value;PARAM="quoted:value":VALUE`
fn content_line(line: &str) -> Result<Property, Error> {
    let mut quoted = false;
    let mut colon = None;
    for (index, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => {
                colon = Some(index);
                break;
            }
            _ => {}
        }
    }
    let colon = colon.ok_or(Error::Syntax("line without a value"))?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = split_unquoted(head, ';').into_iter();
    let name = parts.next().unwrap_or_default().trim().to_ascii_uppercase();
    if name.is_empty() {
        return Err(Error::Syntax("line without a name"));
    }
    let params = parts
        .filter_map(|part| {
            let (key, value) = part.split_once('=')?;
            Some((
                key.trim().to_ascii_uppercase(),
                value.trim().trim_matches('"').to_owned(),
            ))
        })
        .collect();
    Ok(Property {
        name,
        params,
        value: value.to_owned(),
    })
}

fn split_unquoted(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut quoted = false;
    let mut start = 0;
    for (index, c) in text.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if c == separator && !quoted {
            parts.push(&text[start..index]);
            start = index + c.len_utf8();
        }
    }
    parts.push(&text[start..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calendar(body: &str) -> Vec<u8> {
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").into_bytes()
    }

    fn first_event(cal: &Component) -> &Component {
        cal.children_named("VEVENT").next().expect("an event")
    }

    #[test]
    fn unfolds_and_unescapes() {
        let cal = parse(&calendar(
            "BEGIN:VEVENT\r\nSUMMARY:Escaped\\, comma\\;\r\n  folded text\\nline\r\nEND:VEVENT\r\n",
        ))
        .unwrap();
        let summary = first_event(&cal).get("SUMMARY").unwrap();
        assert_eq!(summary.text(), "Escaped, comma; folded text\nline");
    }

    #[test]
    fn params_and_quoted_colons() {
        let cal = parse(&calendar(
            "BEGIN:VEVENT\r\nDTSTART;tzid=\"A:B\";VALUE=DATE-TIME:20260101T000000\r\nEND:VEVENT\r\n",
        ))
        .unwrap();
        let start = first_event(&cal).get("DTSTART").unwrap();
        assert_eq!(start.param("TZID"), Some("A:B"));
        assert_eq!(start.param("VALUE"), Some("DATE-TIME"));
        assert_eq!(start.value, "20260101T000000");
    }

    #[test]
    fn thai_title_folded_mid_character_survives() {
        let title = "ประชุมทีม".as_bytes();
        // Fold after the first byte of the second character (each is 3 bytes).
        let mut feed = b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:".to_vec();
        feed.extend_from_slice(&title[..4]);
        feed.extend_from_slice(b"\r\n ");
        feed.extend_from_slice(&title[4..]);
        feed.extend_from_slice(b"\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
        let cal = parse(&feed).unwrap();
        assert_eq!(first_event(&cal).get("SUMMARY").unwrap().text(), "ประชุมทีม");
    }

    #[test]
    fn bom_and_lf_only_accepted() {
        let mut feed = vec![0xEF, 0xBB, 0xBF];
        feed.extend_from_slice(
            b"BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:a\nEND:VEVENT\nEND:VCALENDAR\n",
        );
        let cal = parse(&feed).unwrap();
        assert_eq!(first_event(&cal).get("UID").unwrap().value, "a");
    }

    #[test]
    fn missing_end_vcalendar_is_envelope_error() {
        assert_eq!(
            parse(b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\n"),
            Err(Error::Envelope)
        );
        assert_eq!(parse(b"<html>sign in</html>"), Err(Error::Envelope));
    }

    #[test]
    fn mismatched_end_is_syntax_error() {
        assert!(matches!(
            parse(&calendar("BEGIN:VEVENT\r\nEND:VTODO\r\n")),
            Err(Error::Syntax(_))
        ));
    }

    #[test]
    fn nested_components() {
        let cal = parse(&calendar(
            "BEGIN:VTIMEZONE\r\nTZID:X\r\nBEGIN:STANDARD\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\n\
             BEGIN:DAYLIGHT\r\nTZOFFSETTO:+0200\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n\
             BEGIN:VEVENT\r\nUID:e\r\nEND:VEVENT\r\n",
        ))
        .unwrap();
        assert_eq!(cal.name, "VCALENDAR");
        let zone = cal.children_named("VTIMEZONE").next().unwrap();
        assert_eq!(zone.get("TZID").unwrap().value, "X");
        let names: Vec<_> = zone.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["STANDARD", "DAYLIGHT"]);
        assert_eq!(first_event(&cal).get("UID").unwrap().value, "e");
    }
}
