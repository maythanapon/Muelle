//! Lines of text in fonts of our own, for the date on the desktop.

use super::*;
use anyhow::Context;
use windows::{
    Win32::Graphics::DirectWrite::{
        DWRITE_CONTAINER_TYPE_UNKNOWN, DWRITE_LINE_METRICS, DWRITE_TEXT_RANGE, IDWriteFactory5,
        IDWriteFont3, IDWriteFontCollection, IDWriteFontFile, IDWriteInMemoryFontFileLoader,
        IDWriteLocalizedStrings, IDWriteTextLayout1,
    },
    core::{HSTRING, PCWSTR},
};

/// A font loaded from memory rather than installed in Windows.
pub struct Typeface {
    collection: IDWriteFontCollection,
    family: HSTRING,
    font: IDWriteFont3,
    /// The height of its capitals, for a size of 1.
    cap: f32,
    /// Last, to outlive the fonts, which read their data through it.
    _loader: Loader,
}

struct Loader {
    factory: IDWriteFactory5,
    files: IDWriteInMemoryFontFileLoader,
}

impl Drop for Loader {
    fn drop(&mut self) {
        // SAFETY: Balances its registration, once.
        unsafe {
            let _ = self.factory.UnregisterFontFileLoader(&self.files);
        }
    }
}

impl Typeface {
    /// Whether it has every letter of `text`.
    pub fn covers(&self, text: &str) -> bool {
        text.chars().all(|letter| {
            // SAFETY: Read-only query of a live font.
            letter.is_whitespace() || unsafe { self.font.HasCharacter(u32::from(letter)) }.as_bool()
        })
    }
}

pub struct Line<'a> {
    pub text: &'a str,
    pub face: &'a Typeface,
    /// The height of its capitals, in pixels.
    pub cap: f32,
    /// Extra room after each letter, in pixels.
    pub tracking: f32,
    /// From the baseline above, or from the top for the first one.
    pub baseline: f32,
}

/// Which edge the lines share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Center,
    Right,
}

/// Letters that join or stack: spacing them out breaks the word.
fn joins(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(u32::from(c), 0x0590..=0x0FFF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF))
}

impl Gfx {
    /// Reads a TTF, OTF, WOFF or WOFF2 font.
    pub fn typeface(&self, bytes: &[u8]) -> Result<Typeface> {
        let factory: IDWriteFactory5 = self.dwrite.cast()?;
        // SAFETY: `bytes` and every output live through the calls. Without an
        // owner object the loader keeps its own copy of the data.
        unsafe {
            let loader = factory.CreateInMemoryFontFileLoader()?;
            factory.RegisterFontFileLoader(&loader)?;
            let registered = Loader {
                factory: factory.clone(),
                files: loader.clone(),
            };
            let web = bytes.starts_with(b"wOFF") || bytes.starts_with(b"wOF2");
            let unpacked;
            let data = if web {
                let kind = factory.AnalyzeContainerType(bytes.as_ptr().cast(), bytes.len() as u32);
                anyhow::ensure!(kind != DWRITE_CONTAINER_TYPE_UNKNOWN, "unknown font file");
                let stream =
                    factory.UnpackFontFile(kind, bytes.as_ptr().cast(), bytes.len() as u32)?;
                let size = stream.GetFileSize()?;
                anyhow::ensure!(size <= MAX_FONT, "font too large");
                let (mut start, mut context) = (std::ptr::null_mut(), std::ptr::null_mut());
                stream.ReadFileFragment(&mut start, 0, size, &mut context)?;
                unpacked = std::slice::from_raw_parts(start.cast::<u8>(), size as usize).to_vec();
                stream.ReleaseFileFragment(context);
                unpacked.as_slice()
            } else {
                bytes
            };
            let file: IDWriteFontFile = loader.CreateInMemoryFontFileReference(
                &factory,
                data.as_ptr().cast(),
                data.len() as u32,
                None,
            )?;
            let builder = factory.CreateFontSetBuilder()?;
            builder.AddFontFile(&file)?;
            let set = builder.CreateFontSet()?;
            let collection = factory.CreateFontCollectionFromFontSet(&set)?;
            anyhow::ensure!(collection.GetFontFamilyCount() > 0, "font without letters");
            let family = collection.GetFontFamily(0)?;
            let font = family.GetFont(0)?;
            let mut metrics = Default::default();
            font.GetMetrics(&mut metrics);
            let units = f32::from(metrics.Base.designUnitsPerEm.max(1));
            let cap = f32::from(metrics.Base.capHeight) / units;
            Ok(Typeface {
                font: font.cast()?,
                family: first(&family.GetFamilyNames()?)?,
                collection: collection.cast()?,
                // Some fonts leave it empty.
                cap: if (0.3..1.2).contains(&cap) { cap } else { 0.7 },
                _loader: registered,
            })
        }
    }

    /// `lines` one under another in `color`, with `margin` pixels around them
    /// for accents and a shadow.
    pub fn caption_brush(
        &self,
        lines: &[Line],
        edge: Edge,
        color: Color,
        margin: f32,
    ) -> Result<LabelBrush> {
        struct Placed {
            layout: IDWriteTextLayout,
            width: f32,
            top: f32,
        }
        let mut placed = Vec::with_capacity(lines.len());
        let (mut baseline, mut widest, mut bottom) = (margin, 1.0_f32, 1.0_f32);
        for line in lines {
            let utf16: Vec<u16> = line.text.encode_utf16().collect();
            baseline += line.baseline;
            // SAFETY: Strings, fonts and outputs live through each call.
            let (layout, metrics, ascent) = unsafe {
                let format = self.dwrite.CreateTextFormat(
                    PCWSTR(line.face.family.as_ptr()),
                    &line.face.collection,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    (line.cap / line.face.cap).max(1.0),
                    w!(""),
                )?;
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let layout = self
                    .dwrite
                    .CreateTextLayout(&utf16, &format, 16_384.0, 4_096.0)?;
                if line.tracking > 0.0 && !joins(line.text) {
                    // Not after the last letter, so the line stays centred.
                    let last = line.text.chars().next_back().map_or(0, char::len_utf16);
                    let range = DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: (utf16.len() - last) as u32,
                    };
                    layout.cast::<IDWriteTextLayout1>()?.SetCharacterSpacing(
                        0.0,
                        line.tracking,
                        0.0,
                        range,
                    )?;
                }
                let mut metrics = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut metrics)?;
                let (mut rows, mut count) = ([DWRITE_LINE_METRICS::default()], 0);
                layout.GetLineMetrics(Some(&mut rows), &mut count)?;
                (layout, metrics, rows[0].baseline)
            };
            let width = metrics.widthIncludingTrailingWhitespace;
            widest = widest.max(width);
            bottom = baseline;
            placed.push(Placed {
                layout,
                width,
                top: baseline - ascent,
            });
        }
        let (width, height) = (
            (widest + 2.0 * margin).ceil().min(8_192.0),
            (bottom + margin).ceil().min(8_192.0),
        );
        let ink = rgb(
            f32::from(color.R) / 255.0,
            f32::from(color.G) / 255.0,
            f32::from(color.B) / 255.0,
            f32::from(color.A) / 255.0,
        );
        let brush = self.draw(width as u32, height as u32, |dc| {
            // SAFETY: The brush and the layouts live for the drawing calls.
            unsafe {
                let ink = dc.CreateSolidColorBrush(&ink, None)?;
                for line in &placed {
                    let room = widest - line.width;
                    let left = match edge {
                        Edge::Left => 0.0,
                        Edge::Center => room / 2.0,
                        Edge::Right => room,
                    };
                    let at = Vector2 {
                        X: (margin + left).round(),
                        Y: line.top.round(),
                    };
                    dc.DrawTextLayout(at, &line.layout, &ink, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
            }
            Ok(())
        })?;
        Ok(LabelBrush {
            brush,
            width,
            height,
        })
    }
}

/// The largest font read, unpacked.
const MAX_FONT: u64 = 32 * 1024 * 1024;

/// Any one of the names: they all find the family.
unsafe fn first(names: &IDWriteLocalizedStrings) -> Result<HSTRING> {
    // SAFETY: The buffer holds the name and its terminator.
    unsafe {
        let mut name = vec![0; names.GetStringLength(0)? as usize + 1];
        names.GetString(0, &mut name)?;
        name.pop();
        windows::core::Result::Ok(HSTRING::from_wide(&name))
    }
    .context("font without a name")
}
