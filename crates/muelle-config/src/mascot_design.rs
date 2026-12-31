//! The user's own mascot, as an AI writes it: half a body in text, a palette
//! and where its face goes. Muelle adds the outline, the faces and the step,
//! so every design moves and reacts like the built-in ones. What is accepted
//! and how it is drawn live here, for the Dock and Settings alike.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

/// Columns drawn by the design, mirrored onto the right.
const HALF: usize = 12;
/// Column `c` of the half mirrors to `MIRROR - c`; the rest is for a tail.
const MIRROR: usize = 23;
/// Every design's width, in cells: the built-in pets' too.
pub const MASCOT_COLUMNS: usize = 26;
const ROWS: std::ops::RangeInclusive<usize> = 14..=25;
/// A row of the body this long was miscounted; any other is another thing.
const SLIP: std::ops::RangeInclusive<usize> = 8..=16;
const MAX_PIECES: usize = 6;
const MAX_COLORS: usize = 16;
const MAX_NAME: usize = 24;
/// The longest answer read: a design takes about 2 KB.
const MAX_TEXT: usize = 64 * 1024;
/// Cells from here on are the design's own colors, in its palette's order.
const OWN: u8 = 128;
const EMPTY: u8 = b'.';
const OUTLINE: u8 = b'k';

type Grid = Vec<Vec<u8>>;

/// The colors every mascot shares, by the renderer's cell: outline, eyes,
/// cheeks, mouth, tear and white.
fn shared(cell: u8) -> Option<[u8; 3]> {
    Some(match cell {
        b'k' | b'e' => [43, 20, 18],
        b'p' => [244, 140, 140],
        b'm' => [226, 70, 60],
        b'b' => [70, 160, 235],
        b'w' => [255, 255, 255],
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MascotFace {
    Neutral,
    Happy,
    Love,
    Sad,
    Sleep,
}

impl MascotFace {
    pub const ALL: [Self; 5] = [
        Self::Neutral,
        Self::Happy,
        Self::Love,
        Self::Sad,
        Self::Sleep,
    ];
}

/// Rows drawn from a cell of the whole grid, not mirrored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MascotPiece {
    row: usize,
    col: usize,
    rows: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Eyes {
    row: usize,
    col: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum MouthStyle {
    Cat,
    Smile,
    /// The body draws its own: a beak, a muzzle, a grille.
    #[serde(other)]
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Mouth {
    row: usize,
    style: MouthStyle,
}

/// A design that passed every check (see `MascotDesign::from_text`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MascotDesign {
    name: String,
    palette: BTreeMap<char, String>,
    body: Vec<String>,
    #[serde(default)]
    back: Vec<MascotPiece>,
    #[serde(default)]
    front: Vec<MascotPiece>,
    eyes: Eyes,
    mouth: Mouth,
    /// The left foot's first and last columns.
    feet: [usize; 2],
    /// The color of its hands when it lifts weights.
    hand: char,
}

/// Maximum number of personalized mascots kept in Settings so creating or
/// importing a new one does not overwrite earlier ones (issue #441).
pub const MAX_CUSTOM_MASCOTS: usize = 8;

/// What the configuration holds: a damaged design counts as none, without
/// losing the rest of the settings.
pub(crate) fn saved<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<MascotDesign>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| {
        serde_json::from_value::<MascotDesign>(value)
            .ok()?
            .checked()
            .ok()
    }))
}

/// Saved custom mascots in configuration: damaged entries are skipped without
/// losing the valid ones or the rest of the settings, duplicates are removed,
/// and the collection stays bounded by `MAX_CUSTOM_MASCOTS`.
pub(crate) fn saved_list<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<MascotDesign>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    let Some(serde_json::Value::Array(items)) = value else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in items {
        let Some(design) = serde_json::from_value::<MascotDesign>(item)
            .ok()
            .and_then(|design| design.checked().ok())
        else {
            continue;
        };
        if !out.contains(&design) {
            out.push(design);
            if out.len() >= MAX_CUSTOM_MASCOTS {
                break;
            }
        }
    }
    Ok(out)
}

/// Keeps `list` valid, deduplicated, bounded by `MAX_CUSTOM_MASCOTS`, and
/// ensures an active `mascot_design` is represented in it (migrating older
/// configs that only had a single `mascotDesign`).
pub(crate) fn sanitize_list(
    list: Vec<MascotDesign>,
    active: Option<&MascotDesign>,
) -> Vec<MascotDesign> {
    let mut out = Vec::new();
    for design in list {
        if let Ok(valid) = design.checked()
            && !out.contains(&valid)
        {
            out.push(valid);
            if out.len() >= MAX_CUSTOM_MASCOTS {
                break;
            }
        }
    }
    if let Some(active) = active
        && let Ok(valid) = active.clone().checked()
        && !out.contains(&valid)
    {
        if out.len() >= MAX_CUSTOM_MASCOTS {
            out.remove(0);
        }
        out.push(valid);
    }
    out
}

/// An answer as it was before a chat's copy button wrote it as Markdown, with a
/// backslash at the end of each line and its spaces as entities.
fn unescaped(text: &str) -> String {
    let text = text
        .replace("&#x20;", " ")
        .replace("&nbsp;", " ")
        .replace('\u{a0}', " ")
        .replace("&quot;", "\"")
        .replace(['\u{201c}', '\u{201d}'], "\"")
        .replace('\u{2026}', "...");
    let mut plain = String::with_capacity(text.len());
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        if c != '\\' {
            plain.push(c);
        } else if let Some(next) = rest.next_if(|&next| "\"\\/bfnrtu".contains(next)) {
            // What JSON does escape.
            plain.extend([c, next]);
        }
    }
    plain
}

impl MascotDesign {
    /// The design in an AI's answer, whatever surrounds it. The error says
    /// what to correct, in the AI's terms.
    pub fn from_text(text: &str) -> Result<Self, String> {
        if text.len() > MAX_TEXT {
            return Err("the answer is too long".into());
        }
        let text = unescaped(text);
        let json = text
            .find('{')
            .zip(text.rfind('}'))
            .and_then(|(from, to)| text.get(from..=to))
            .ok_or("there is no JSON object in the answer")?;
        serde_json::from_str::<Self>(json)
            .map_err(|error| error.to_string())?
            .checked()
    }

    /// Gives a color to the letters of the drawing that have none: the one of
    /// the same letter in the other case, or the base's of the instructions.
    fn mend_palette(&mut self) {
        let drawn: std::collections::BTreeSet<char> = self
            .body
            .iter()
            .chain(self.back.iter().chain(&self.front).flat_map(|p| &p.rows))
            .flat_map(|row| row.chars())
            .chain([self.hand])
            .filter(char::is_ascii_alphabetic)
            .collect();
        for key in drawn {
            let own = u8::try_from(key).is_ok_and(|key| shared(key).is_some());
            if own || self.palette.contains_key(&key) {
                continue;
            }
            let upper = key.to_ascii_uppercase();
            let twin = if key == upper {
                key.to_ascii_lowercase()
            } else {
                upper
            };
            let color = self.palette.get(&twin).cloned().or_else(|| match upper {
                'I' => Some("#f29a94".to_owned()),
                'L' => Some("#fff0d6".to_owned()),
                'N' => Some("#7a3b30".to_owned()),
                // The shade of the main color.
                'S' => self
                    .palette
                    .get(&'A')
                    .and_then(|main| rgb(main))
                    .map(|main| {
                        let [r, g, b] = main.map(|part| u16::from(part) * 7 / 10);
                        format!("#{r:02x}{g:02x}{b:02x}")
                    }),
                _ => None,
            });
            if let Some(color) = color {
                self.palette.insert(key, color);
            }
        }
    }

    /// Puts right the slips AIs make when they count cells: a row of the body
    /// too long or too short, a hole in the face or belly, a piece that sticks
    /// out of the grid. The silhouette is counted from its outer edge, so a row
    /// is cut or filled at the centre. `mend` in the site's port does the same.
    fn mend(&mut self) {
        self.mend_palette();
        for row in &mut self.body {
            let columns = row.len();
            if !row.is_ascii() || !SLIP.contains(&columns) {
                continue;
            }
            row.truncate(HALF);
            if let Some(last) = row.chars().last() {
                row.extend(std::iter::repeat_n(last, HALF - row.len()));
            }
        }
        for y in self.solid() {
            if let Some(row) = self.body.get_mut(y).filter(|row| row.is_ascii()) {
                let mut near = '.';
                *row = row
                    .char_indices()
                    .map(|(x, key)| {
                        if x >= HALF / 2 && key != '.' {
                            near = key;
                        }
                        if x >= HALF / 2 { near } else { key }
                    })
                    .collect();
            }
        }
        let height = self.body.len();
        for piece in self.back.iter_mut().chain(&mut self.front) {
            piece.rows.truncate(height.saturating_sub(piece.row));
            for row in &mut piece.rows {
                *row = row
                    .chars()
                    .take(MASCOT_COLUMNS.saturating_sub(piece.col))
                    .collect();
            }
        }
        for pieces in [&mut self.back, &mut self.front] {
            pieces.retain(|piece| piece.rows.iter().any(|row| !row.is_empty()));
        }
    }

    /// The rows of the face and the belly. Mirrored, a hole there splits it in
    /// two. The last two rows are its feet, with a gap between them.
    fn solid(&self) -> std::ops::Range<usize> {
        let end = self.mouth.row.saturating_add(3);
        self.eyes.row.saturating_sub(3)..end.min(self.body.len().saturating_sub(2))
    }

    /// Itself, tidied, if it can be drawn.
    fn checked(mut self) -> Result<Self, String> {
        self.mend();
        let mut wrong = Vec::new();
        self.name = self
            .name
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_NAME)
            .collect::<String>()
            .trim()
            .to_owned();
        // The shared colors are not the design's to change.
        self.palette
            .retain(|key, _| !u8::try_from(*key).is_ok_and(|key| shared(key).is_some()));
        if self.palette.is_empty() || self.palette.len() > MAX_COLORS {
            wrong.push(format!("palette has {} colors", self.palette.len()));
        }
        for (key, value) in &self.palette {
            if !key.is_ascii_alphanumeric() || rgb(value).is_none() {
                wrong.push(format!("palette {key:?}: {value:?} is not a color"));
            }
        }
        if !ROWS.contains(&self.body.len()) {
            wrong.push(format!(
                "body has {} rows, it needs 14 to 25",
                self.body.len()
            ));
        }
        for (y, row) in self.body.iter_mut().enumerate() {
            let columns = row.chars().count();
            if columns != HALF {
                wrong.push(format!(
                    "body row {y} has {columns} characters, it needs 12"
                ));
            } else if row.is_ascii() {
                // The outline's column.
                row.replace_range(..1, ".");
            }
        }
        if self.back.len() > MAX_PIECES || self.front.len() > MAX_PIECES {
            wrong.push("too many pieces in back or front".into());
        }
        let height = self.body.len();
        for piece in self.back.iter().chain(&self.front) {
            let wide = piece.rows.iter().map(|row| row.chars().count()).max();
            if piece.row.saturating_add(piece.rows.len()) > height
                || piece.col.saturating_add(wide.unwrap_or(0)) > MASCOT_COLUMNS
            {
                wrong.push(format!(
                    "the piece at row {}, col {} leaves the grid",
                    piece.row, piece.col
                ));
            }
        }
        let unknown: std::collections::BTreeSet<char> = self
            .body
            .iter()
            .chain(self.back.iter().chain(&self.front).flat_map(|p| &p.rows))
            .flat_map(|row| row.chars())
            .filter(|&c| c != '.' && self.cell(c).is_none())
            .collect();
        if !unknown.is_empty() {
            wrong.push(format!("characters not in the palette: {unknown:?}"));
        }
        self.eyes.col = self.eyes.col.clamp(6, 8);
        // Every mark of every face stays on the grid.
        if self.eyes.row < 2 || self.eyes.row.saturating_add(5) > height {
            wrong.push(format!("eyes.row {} leaves no room", self.eyes.row));
        }
        if self.mouth.row <= self.eyes.row || self.mouth.row.saturating_add(3) > height {
            wrong.push(format!("mouth.row {} leaves no room", self.mouth.row));
        }
        // Further out than the face, gills or an arm may stand apart.
        let solid = self.solid();
        for (y, row) in self.body.iter().enumerate() {
            let inner = row.get(HALF / 2..).unwrap_or_default();
            if solid.contains(&y) && inner.trim_start_matches('.').contains('.') {
                wrong.push(format!(
                    "body row {y} has a hole before the centre: {row:?}"
                ));
            } else if solid.contains(&y) && row.ends_with('.') {
                wrong.push(format!("body row {y} is empty"));
            }
        }
        let widest = self.body.iter().filter_map(|row| row.find(|c| c != '.'));
        if widest.min().is_none_or(|edge| edge > 3) {
            wrong.push("the body is too narrow: its widest row starts by column 3".into());
        }
        self.feet = self.feet.map(|column| column.min(HALF - 1));
        if self.cell(self.hand).is_none() {
            wrong.push(format!("hand {:?} is not in the palette", self.hand));
        }
        if wrong.is_empty() {
            Ok(self)
        } else {
            wrong.truncate(12);
            Err(wrong.join("; "))
        }
    }

    /// The first row over the face that is wide and open at the centre: a head
    /// drawn inside out, which mirrored is two peaks. Only ears are apart. For
    /// new drawings: one already in use is still drawn.
    #[must_use]
    pub fn split_head(&self) -> Option<usize> {
        self.body
            .iter()
            .take(self.eyes.row.saturating_sub(3))
            .position(|row| row.ends_with('.') && row.chars().filter(|&c| c != '.').count() > 5)
    }

    /// The renderer's cell for a character of the design.
    fn cell(&self, key: char) -> Option<u8> {
        if let Ok(key) = u8::try_from(key)
            && shared(key).is_some()
        {
            return Some(key);
        }
        let index = self.palette.keys().position(|&own| own == key)?;
        u8::try_from(index)
            .ok()
            .filter(|&i| usize::from(i) < MAX_COLORS)
            .map(|i| OWN + i)
    }

    /// The color of a cell of `grid`; `None` where nothing is drawn.
    #[must_use]
    pub fn color(&self, cell: u8) -> Option<[u8; 3]> {
        match cell.checked_sub(OWN) {
            Some(index) => rgb(self.palette.values().nth(index.into())?),
            None => shared(cell),
        }
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn hand(&self) -> [u8; 3] {
        self.cell(self.hand)
            .and_then(|cell| self.color(cell))
            .unwrap_or([255; 3])
    }

    /// Its rows, with the outline's above and below.
    #[must_use]
    pub fn rows(&self) -> usize {
        self.body.len() + 2
    }

    /// The centre of its left eye: row and column of the whole grid.
    #[must_use]
    pub const fn eye(&self) -> (usize, usize) {
        (self.eyes.row + 1, self.eyes.col)
    }

    #[must_use]
    pub const fn mouth_row(&self) -> usize {
        self.mouth.row + 1
    }

    /// Its first drawn column on `row` of the whole grid, outline included.
    #[must_use]
    pub fn edge(&self, row: usize) -> usize {
        row.checked_sub(1)
            .and_then(|row| self.body.get(row)?.find(|c| c != '.'))
            .map_or(HALF - 1, |column| column.saturating_sub(1))
    }

    fn stamp(&self, grid: &mut Grid, piece: &MascotPiece) {
        for (y, row) in piece.rows.iter().enumerate() {
            for (x, key) in row.chars().enumerate() {
                if let Some(cell) = self.cell(key) {
                    put(grid, piece.row + 1 + y, piece.col + x, cell);
                }
            }
        }
    }

    /// The mascot with `face`, standing or mid-step, cell by cell.
    #[must_use]
    pub fn grid(&self, face: MascotFace, step: bool) -> Vec<Vec<u8>> {
        let blank: Grid = vec![vec![EMPTY; MASCOT_COLUMNS]; self.rows()];
        let mut body = blank.clone();
        for (y, row) in self.body.iter().enumerate() {
            for (x, key) in row.chars().enumerate() {
                if let Some(cell) = self.cell(key) {
                    put(&mut body, y + 1, x, cell);
                    put(&mut body, y + 1, MIRROR - x, cell);
                }
            }
        }
        let mut back = blank;
        for piece in &self.back {
            self.stamp(&mut back, piece);
        }
        // Each with its own outline, so a tail stands out from the body.
        outline(&mut body);
        outline(&mut back);
        for (row, behind) in body.iter_mut().zip(back) {
            for (cell, behind) in row.iter_mut().zip(behind) {
                if *cell == EMPTY {
                    *cell = behind;
                }
            }
        }
        for piece in &self.front {
            self.stamp(&mut body, piece);
        }
        if step {
            self.lift_foot(&mut body);
        }
        self.draw_face(&mut body, face);
        body
    }

    /// Its left foot a cell off the ground.
    fn lift_foot(&self, grid: &mut Grid) {
        let ground = grid.len() - 1;
        let (from, to) = (
            self.feet[0].min(self.feet[1]),
            self.feet[0].max(self.feet[1]),
        );
        let foot = from.saturating_sub(1)..=to + 1;
        let (above, below) = grid.split_at_mut(ground);
        if let (Some(above), Some(below)) = (above.last_mut(), below.first_mut()) {
            for (sole, floor) in above[foot.clone()].iter_mut().zip(&mut below[foot]) {
                if *floor != EMPTY {
                    *sole = OUTLINE;
                    *floor = EMPTY;
                }
            }
        }
    }

    fn draw_face(&self, grid: &mut Grid, face: MascotFace) {
        // Rows and columns from the eye's centre, mirrored onto the other.
        let eyes: &[(usize, usize)] = match face {
            MascotFace::Neutral => &[(0, 2), (1, 2), (2, 2)],
            MascotFace::Happy => &[(1, 0), (0, 1), (0, 2), (1, 3)],
            MascotFace::Love => &[(0, 1), (0, 2), (1, 3), (2, 1), (2, 2)],
            MascotFace::Sad => &[(1, 0), (2, 1), (2, 2), (1, 3)],
            MascotFace::Sleep => &[(1, 1), (1, 2), (1, 3)],
        };
        let (row, column) = self.eye();
        let (top, left) = (row - 1, column - 2);
        let cheeks = [(3, 0), (3, 1)].map(|at| (at, b'p'));
        for ((y, x), cell) in eyes.iter().map(|&at| (at, b'e')).chain(cheeks) {
            put(grid, top + y, left + x, cell);
            put(grid, top + y, MIRROR - left - x, cell);
        }
        const OPEN: &[&str] = &["eeee", "emme", ".ee."];
        let (at, mouth): (usize, &[&str]) = match (self.mouth.style, face) {
            (MouthStyle::None, _) => (0, &[]),
            (_, MascotFace::Happy | MascotFace::Love) => (10, OPEN),
            (_, MascotFace::Sad) => (10, &[".ee.", "e..e"]),
            (_, MascotFace::Sleep) => (10, &[".ee.", "eppe", ".ee."]),
            (MouthStyle::Cat, MascotFace::Neutral) => (9, &["e.ee.e", ".e..e."]),
            (MouthStyle::Smile, MascotFace::Neutral) => (10, &["e..e", ".ee."]),
        };
        for (y, line) in mouth.iter().enumerate() {
            for (x, cell) in line.bytes().enumerate().filter(|&(_, c)| c != EMPTY) {
                put(grid, self.mouth_row() + y, at + x, cell);
            }
        }
        if face == MascotFace::Sad {
            for y in 3..5 {
                put(grid, top + y, MIRROR - left - 1, b'b');
            }
        }
    }
}

fn rgb(value: &str) -> Option<[u8; 3]> {
    let hex = value.strip_prefix('#').filter(|hex| hex.len() == 6)?;
    let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

fn put(grid: &mut Grid, row: usize, column: usize, cell: u8) {
    if let Some(place) = grid.get_mut(row).and_then(|row| row.get_mut(column)) {
        *place = cell;
    }
}

/// A dark cell on every free side of what is drawn.
fn outline(grid: &mut Grid) {
    let drawn = grid.clone();
    let is = |y: usize, x: usize| {
        drawn
            .get(y)
            .and_then(|row| row.get(x))
            .is_some_and(|&cell| cell != EMPTY)
    };
    for (y, row) in grid.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            if !is(y, x)
                && (is(y + 1, x)
                    || is(y, x + 1)
                    || (y > 0 && is(y - 1, x))
                    || (x > 0 && is(y, x - 1)))
            {
                *cell = OUTLINE;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAT: &str = include_str!("mascot_design/cat.json");

    fn edited(edit: impl FnOnce(&mut serde_json::Value)) -> Result<MascotDesign, String> {
        let mut value = serde_json::from_str(CAT).map_err(|error| error.to_string())?;
        edit(&mut value);
        MascotDesign::from_text(&value.to_string())
    }

    /// What ChatGPT's copy button gives: its ears are `i`, its palette has `I`.
    #[test]
    fn an_answer_copied_as_markdown_and_short_of_colors_is_read() -> Result<(), String> {
        let copied = include_str!("mascot_design/copied.md");
        let design = MascotDesign::from_text(copied)?;
        assert_eq!(design.name(), "León");
        assert_eq!(design.palette.get(&'i'), design.palette.get(&'I'));
        let short = copied
            .replace("\"L\": \"#fff0d6\",", "")
            .replace("\"S\": \"#c9622b\",", "");
        let palette = MascotDesign::from_text(&short)?.palette;
        assert_eq!(palette.get(&'L').map(String::as_str), Some("#fff0d6"));
        assert_eq!(palette.get(&'S').map(String::as_str), Some("#b28c42"));
        assert!(MascotDesign::from_text(&copied.replace("\"D\": \"#8f3b27\",", "")).is_err());
        Ok(())
    }

    #[test]
    fn an_answer_with_talk_around_it_is_read_and_survives_a_save() -> Result<(), String> {
        let design = MascotDesign::from_text(&format!("Here it is:\n```json\n{CAT}\n```"))?;
        assert_eq!(design.name(), "Tabby");
        let config = crate::Config {
            mascot_character: crate::MascotCharacter::Custom,
            mascot_design: Some(design),
            ..Default::default()
        };
        let text = serde_json::to_string(&config).map_err(|error| error.to_string())?;
        let read: crate::Config = serde_json::from_str(&text).map_err(|error| error.to_string())?;
        assert_eq!(read, config);
        Ok(())
    }

    #[test]
    fn a_damaged_design_is_dropped_without_losing_the_other_settings() -> Result<(), String> {
        let text = r#"{"iconSize":70,"mascotCharacter":"custom","mascotDesign":{"name":"x"}}"#;
        let config: crate::Config =
            serde_json::from_str(text).map_err(|error| error.to_string())?;
        assert_eq!(config.icon_size, 70);
        assert_eq!(config.mascot_design, None);
        Ok(())
    }

    #[test]
    fn saved_custom_mascots_migrate_deduplicate_skip_damaged_and_bound() -> Result<(), String> {
        let mut designs = Vec::new();
        for i in 0..(MAX_CUSTOM_MASCOTS + 2) {
            designs.push(edited(|value| {
                value["name"] = serde_json::Value::String(format!("Pet {i}"));
            })?);
        }
        // Older config with only a single `mascotDesign` migrates into `mascotDesigns`.
        let legacy = crate::Config {
            mascot_character: crate::MascotCharacter::Custom,
            mascot_design: Some(designs[0].clone()),
            ..Default::default()
        }
        .sanitized();
        assert_eq!(legacy.mascot_designs, vec![designs[0].clone()]);

        // Damaged items are skipped, duplicates removed, and list capped at MAX_CUSTOM_MASCOTS.
        let mut raw_list: Vec<serde_json::Value> = vec![
            serde_json::json!({"name": "broken"}),
            serde_json::to_value(&designs[0]).map_err(|e| e.to_string())?,
            serde_json::to_value(&designs[0]).map_err(|e| e.to_string())?,
        ];
        for design in &designs[1..] {
            raw_list.push(serde_json::to_value(design).map_err(|e| e.to_string())?);
        }
        let json = serde_json::json!({
            "mascotCharacter": "custom",
            "mascotDesign": designs[1],
            "mascotDesigns": raw_list,
        })
        .to_string();
        let parsed: crate::Config = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        let clean = parsed.sanitized();
        assert_eq!(clean.mascot_designs.len(), MAX_CUSTOM_MASCOTS);
        assert_eq!(clean.mascot_designs[0].name(), "Pet 0");
        assert_eq!(
            clean.mascot_designs[MAX_CUSTOM_MASCOTS - 1].name(),
            format!("Pet {}", MAX_CUSTOM_MASCOTS - 1)
        );
        Ok(())
    }

    #[test]
    fn what_cannot_be_drawn_is_refused_and_says_why() {
        let refused = |edit: fn(&mut serde_json::Value), why: &str| {
            let error = edited(edit).err().unwrap_or_default();
            assert!(error.contains(why), "{error:?} does not say {why:?}");
        };
        refused(|v| v["body"][3] = "...OO".into(), "row 3 has 5");
        refused(|v| v["body"] = serde_json::json!([]), "0 rows");
        refused(|v| v["body"][3] = "....?OOOOOOO".into(), "'?'");
        refused(|v| v["palette"]["O"] = "orange".into(), "not a color");
        refused(|v| v["eyes"]["row"] = 0.into(), "eyes.row");
        refused(|v| v["mouth"]["row"] = 99.into(), "mouth.row");
        refused(|v| v["hand"] = "?".into(), "hand");
        refused(|v| v["body"][6] = "............".into(), "row 6 is empty");
        assert!(edited(|v| v["body"][6] = ".O.OOccccccc".into()).is_ok());
        assert!(MascotDesign::from_text("no").is_err());
        assert!(MascotDesign::from_text("} {").is_err());
        assert!(MascotDesign::from_text(&"{".repeat(MAX_TEXT + 1)).is_err());
    }

    /// The site's port is tested with the same slips.
    #[test]
    fn miscounted_cells_are_put_right() -> Result<(), String> {
        let cat = MascotDesign::from_text(CAT)?;
        for (y, row) in [
            (3, "...OOOOOSOSOO"),
            (6, "...OOccccc"),
            (6, "...OOccc.ccc"),
            (6, "...OOccccc.."),
        ] {
            assert_eq!(edited(|v| v["body"][y] = row.into())?, cat, "{row}");
        }
        let clipped = edited(|v| v["back"][0]["col"] = 24.into())?;
        assert_eq!(clipped.back[0].rows[4], "OO");
        assert!(
            edited(|v| v["back"][0]["row"] = u64::MAX.into())?
                .back
                .is_empty()
        );
        Ok(())
    }

    /// The site draws the gallery with a port of this (`muelle/src/lib/mascot.js`),
    /// tested against the same file.
    #[test]
    fn it_is_drawn_cell_by_cell_as_on_the_site() -> Result<(), String> {
        let design = MascotDesign::from_text(CAT)?;
        let mut drawn = Vec::new();
        for face in MascotFace::ALL {
            for step in [false, true] {
                let name = format!("{face:?}").to_lowercase();
                let mut text = format!("{name}{}\n", if step { " step" } else { "" });
                for row in design.grid(face, step) {
                    text.extend(row.iter().map(|&cell| match cell.checked_sub(OWN) {
                        Some(own) => design.palette.keys().nth(own.into()).map_or('?', |&k| k),
                        None => char::from(cell),
                    }));
                    text.push('\n');
                }
                drawn.push(text);
            }
        }
        let expected = include_str!("mascot_design/cat.txt").replace("\r\n", "\n");
        assert_eq!(drawn.join("\n"), expected);
        Ok(())
    }

    #[test]
    fn every_face_and_the_step_differ_and_stay_on_a_closed_grid() -> Result<(), String> {
        let design = MascotDesign::from_text(CAT)?;
        let mut seen = std::collections::HashSet::new();
        for face in MascotFace::ALL {
            for step in [false, true] {
                let grid = design.grid(face, step);
                assert_eq!(grid.len(), design.rows());
                assert!(grid.iter().all(|row| row.len() == MASCOT_COLUMNS));
                assert!(
                    grid.iter()
                        .flatten()
                        .all(|&cell| cell == EMPTY || design.color(cell).is_some())
                );
                assert!(seen.insert(grid));
            }
        }
        // Any eye and mouth the checks let through can be drawn.
        for (eye, column, mouth) in [(5, 0, 6), (12, 40, 14)] {
            let design = edited(|v| {
                v["eyes"] = serde_json::json!({"row": eye, "col": column});
                v["mouth"]["row"] = mouth.into();
            })?;
            for face in MascotFace::ALL {
                let _ = design.grid(face, true);
            }
        }
        Ok(())
    }
}
