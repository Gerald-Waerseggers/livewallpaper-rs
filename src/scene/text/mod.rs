//! Turns text into pictures with DirectWrite.
//!
//! The lines are laid out in units of the scene, and drawn with as many pixels as they have on the screen. A picture
//! only says how much of each pixel is covered, so that the color can change without drawing the letters again. Emoji
//! have colors of their own and get a second picture.

mod outline;

use self::outline::{Cover, Outline};
use super::files::Files;
use super::object::Writing;
use crate::Result;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::rc::Rc;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{BOOL, HRESULT, HSTRING, IUnknown, Interface, Ref, implement, w};
use windows_numerics::Vector2;

/// Wallpaper Engine takes the size of a font as points on something with 300 dots per inch.
const PIXELS_PER_POINT: f32 = 300.0 / 72.0;

/// The width of a text that may be as long as it wants.
const ENDLESS: f32 = 1e6;

/// What DirectWrite answers when no letter has colors of its own.
const NO_COLOR: HRESULT = HRESULT(0x8898_500C_u32 as i32);

/// The longest side of a picture in pixels.
const LONGEST: f32 = 8192.0;

pub struct Fonts {
    factory: IDWriteFactory5,
    memory: IDWriteInMemoryFontFileLoader,
    known: RefCell<HashMap<String, Rc<Font>>>,
}

struct Font {
    /// The fonts of a file that belongs to the scene, or nothing for one that Windows has.
    collection: Option<IDWriteFontCollection1>,
    family: HSTRING,
    weight: DWRITE_FONT_WEIGHT,
    style: DWRITE_FONT_STYLE,
    stretch: DWRITE_FONT_STRETCH,
    /// The distance between two lines, and the part of it above the letters' base, for a font with a size of one.
    line: f32,
    ascent: f32,
}

/// Text that has been laid out.
pub struct Lines {
    runs: Vec<Run>,
    /// The width and height in units of the scene.
    pub size: [f32; 2],
}

/// Some letters of the same font next to each other.
#[derive(Clone)]
struct Run {
    face: IDWriteFontFace,
    size: f32,
    glyphs: Vec<u16>,
    advances: Vec<f32>,
    offsets: Vec<DWRITE_GLYPH_OFFSET>,
    sideways: bool,
    level: u32,
    x: f32,
    y: f32,
    /// Red, green, blue and alpha, for a part of an emoji.
    color: Option<[f32; 4]>,
}

/// A picture of text.
pub struct Raster {
    /// The left, top, right and bottom edge in units of the scene, seen from the top left corner of the text.
    pub area: [f32; 4],
    pub width: u32,
    pub height: u32,
    /// One byte for each pixel, or four if the picture has colors.
    pub pixels: Vec<u8>,
}

impl Fonts {
    pub fn new() -> Result<Self> {
        let create = || unsafe {
            let factory: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)?;
            let memory = factory.CreateInMemoryFontFileLoader()?;
            factory.RegisterFontFileLoader(&memory)?;
            Ok::<_, windows::core::Error>((factory, memory))
        };
        let (factory, memory) = create().map_err(|error| format!("DirectWrite cannot be used: {error}"))?;
        Ok(Self { factory, memory, known: RefCell::default() })
    }

    /// Finds a font by the name that scenes use: a file, or `systemfont_` with a name behind it.
    fn font(&self, files: &Files, name: &str) -> Result<Rc<Font>> {
        if let Some(font) = self.known.borrow().get(name) {
            return Ok(font.clone());
        }
        let system = |family: &str| {
            self.system_font(family).map_err(|error| format!("the font {family} cannot be used: {error}"))
        };
        let font = match name.strip_prefix("systemfont_") {
            Some(name) => system(match name {
                "calibri" => "Calibri",
                "cambria" => "Cambria",
                "consolas" => "Consolas",
                "comicsans" => "Comic Sans MS",
                "sansserif" => "Microsoft Sans Serif",
                "segoe" => "Segoe UI",
                "verdana" => "Verdana",
                _ => "Arial",
            }),
            None if name.is_empty() => system("Arial"),
            None => {
                let data = files.read(name)?;
                self.file_font(&data).map_err(|error| format!("the font {name} cannot be used: {error}"))
            }
        };
        let font = Rc::new(font?);
        self.known.borrow_mut().insert(name.to_owned(), font.clone());
        Ok(font)
    }

    fn system_font(&self, name: &str) -> windows::core::Result<Font> {
        let mut collection = None;
        unsafe { self.factory.GetSystemFontCollection(false, &mut collection, false)? };
        let collection = collection.ok_or_else(windows::core::Error::empty)?;
        let (mut index, mut exists) = (0, BOOL::default());
        unsafe {
            collection.FindFamilyName(&HSTRING::from(name), &mut index, &mut exists)?;
            let family = collection.GetFontFamily(if exists.as_bool() { index } else { 0 })?;
            let normal = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL);
            let font = family.GetFirstMatchingFont(normal.0, normal.1, normal.2)?;
            Font::new(None, &font.cast()?)
        }
    }

    fn file_font(&self, data: &[u8]) -> windows::core::Result<Font> {
        unsafe {
            let (start, length) = (data.as_ptr().cast(), data.len() as u32);
            let file = self.memory.CreateInMemoryFontFileReference(&self.factory, start, length, None)?;
            let builder = self.factory.CreateFontSetBuilder()?;
            builder.AddFontFile(&file)?;
            let collection = self.factory.CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?;
            let font = collection.GetFontFamily(0)?.GetFont(0)?;
            Font::new(Some(collection.clone()), &font)
        }
    }

    /// Lays text out. The second result says why another font had to be taken.
    pub fn arrange(&self, files: &Files, writing: &Writing) -> Result<(Lines, Option<String>)> {
        let (font, problem) = match self.font(files, &writing.font) {
            Ok(font) => (font, None),
            Err(error) => (self.font(files, "")?, Some(error)),
        };
        let lines = self.lay_out(&font, writing);
        Ok((lines.map_err(|error| format!("the text cannot be laid out: {error}"))?, problem))
    }

    fn lay_out(&self, font: &Font, writing: &Writing) -> windows::core::Result<Lines> {
        let size = writing.point_size.clamp(0.1, 2000.0) * PIXELS_PER_POINT;
        let collection = font.collection.as_ref().map(|collection| collection.cast::<IDWriteFontCollection>());
        let format = unsafe {
            let (weight, style, stretch) = (font.weight, font.style, font.stretch);
            let collection = collection.transpose()?;
            let format = self.factory.CreateTextFormat(
                &font.family,
                collection.as_ref(),
                weight,
                style,
                stretch,
                size,
                w!(""),
            )?;
            let one_row = writing.limit_rows && writing.max_rows <= 1;
            format.SetWordWrapping(match (writing.limit_width, one_row) {
                (false, _) => DWRITE_WORD_WRAPPING_NO_WRAP,
                (true, true) => DWRITE_WORD_WRAPPING_CHARACTER,
                (true, false) => DWRITE_WORD_WRAPPING_WRAP,
            })?;
            let line = (font.line * size + writing.spacing[1]).max(1.0);
            format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line, font.ascent * size)?;
            format
        };
        let width = if writing.limit_width { writing.max_width.max(1.0) } else { ENDLESS };
        let lay_out = |text: &[u16]| unsafe {
            let layout = self.factory.CreateTextLayout(text, &format, width, ENDLESS)?;
            if writing.spacing[0] != 0.0 {
                let all = DWRITE_TEXT_RANGE { startPosition: 0, length: text.len() as u32 };
                layout.cast::<IDWriteTextLayout1>()?.SetCharacterSpacing(0.0, writing.spacing[0], 0.0, all)?;
            }
            Ok::<_, windows::core::Error>(layout)
        };
        let mut text: Vec<u16> = writing.text.replace("\r\n", "\n").encode_utf16().collect();
        let mut layout = lay_out(&text)?;
        if writing.limit_rows {
            let rows = writing.max_rows.max(1) as usize;
            if let Some(end) = end_of_row(&layout, rows)? {
                text.truncate(end);
                if writing.ellipsis {
                    let fits = |end: usize| {
                        let mut short = text[..end].to_vec();
                        while short.last().is_some_and(|&last| last == u16::from(b' ')) {
                            short.pop();
                        }
                        short.push(0x2026);
                        Ok::<_, windows::core::Error>(end_of_row(&lay_out(&short)?, rows)?.is_none().then_some(short))
                    };
                    // The dots need the place of some letters.
                    let mut end = text.len();
                    text = loop {
                        // Half of a letter with two parts would show as a box.
                        end -= usize::from(end > 0 && (0xD800..0xDC00).contains(&text[end - 1]));
                        match fits(end)? {
                            Some(short) => break short,
                            None if end == 0 => break Vec::new(),
                            None => end -= 1,
                        }
                    };
                }
                layout = lay_out(&text)?;
            }
        }

        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            layout.GetMetrics(&mut metrics)?;
            // A little more, so that no word has to go to the next line because of rounding.
            layout.SetMaxWidth(metrics.width.max(1.0) + 0.1)?;
            layout.SetTextAlignment(match writing.horizontal.as_str() {
                _ if writing.block_align => DWRITE_TEXT_ALIGNMENT_JUSTIFIED,
                "left" => DWRITE_TEXT_ALIGNMENT_LEADING,
                "right" => DWRITE_TEXT_ALIGNMENT_TRAILING,
                _ => DWRITE_TEXT_ALIGNMENT_CENTER,
            })?;
        }
        let collector = Rc::new(RefCell::new(Vec::new()));
        let renderer: IDWriteTextRenderer = Collector(collector.clone()).into();
        unsafe { layout.Draw(None, &renderer, 0.0, 0.0)? };
        let mut runs = Vec::new();
        for run in collector.take() {
            match self.colors(&run)? {
                Some(colored) => runs.extend(colored),
                None => runs.push(run),
            }
        }
        // The space behind the last letter does not count.
        let ink = unsafe { layout.GetOverhangMetrics()? }.right;
        let width = if text.is_empty() { 0.0 } else { (metrics.width.max(1.0) + 0.1 + ink).max(0.0) };
        Ok(Lines { runs, size: [width, metrics.height] })
    }

    /// Takes emoji apart into layers that have one color each.
    fn colors(&self, run: &Run) -> windows::core::Result<Option<Vec<Run>>> {
        if !run.face.cast::<IDWriteFontFace2>().is_ok_and(|face| unsafe { face.IsColorFont() }.as_bool()) {
            return Ok(None);
        }
        let formats = DWRITE_GLYPH_IMAGE_FORMATS_TRUETYPE | DWRITE_GLYPH_IMAGE_FORMATS_CFF;
        let formats = formats | DWRITE_GLYPH_IMAGE_FORMATS_COLR;
        let origin = Vector2 { X: run.x, Y: run.y };
        let natural = DWRITE_MEASURING_MODE_NATURAL;
        let layers = run.with(1.0, |glyphs| unsafe {
            self.factory.TranslateColorGlyphRun(origin, glyphs, None, formats, natural, None, 0)
        });
        let layers = match layers {
            Ok(layers) => layers,
            Err(error) if error.code() == NO_COLOR => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut runs = Vec::new();
        while unsafe { layers.MoveNext()? }.as_bool() {
            // SAFETY: the layer stays until the next call of MoveNext.
            let layer = unsafe { &(*layers.GetCurrentRun()?).Base };
            let color = layer.runColor;
            let color = match layer.paletteIndex {
                // Such a part has the color of the text.
                0xFFFF => [1.0; 4],
                _ => [color.r, color.g, color.b, color.a],
            };
            let copy = unsafe { Run::copy(&layer.glyphRun, layer.baselineOriginX, layer.baselineOriginY) };
            runs.extend(copy.map(|run| Run { color: Some(color), ..run }));
        }
        Ok(Some(runs))
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        self.known.borrow_mut().clear();
        let _ = unsafe { self.factory.UnregisterFontFileLoader(&self.memory) };
    }
}

/// The number of letters until the end of a row, if the text has more rows than that.
fn end_of_row(layout: &IDWriteTextLayout, rows: usize) -> windows::core::Result<Option<usize>> {
    let mut count = 0;
    // This first call fails, but it tells how many there are.
    let _ = unsafe { layout.GetLineMetrics(None, &mut count) };
    if count as usize <= rows {
        return Ok(None);
    }
    let mut lines = vec![DWRITE_LINE_METRICS::default(); count as usize];
    unsafe { layout.GetLineMetrics(Some(&mut lines), &mut count)? };
    let end: u32 = lines[..rows].iter().map(|line| line.length).sum();
    Ok(Some((end - lines[rows - 1].newlineLength) as usize))
}

impl Font {
    unsafe fn new(collection: Option<IDWriteFontCollection1>, font: &IDWriteFont3) -> windows::core::Result<Self> {
        unsafe {
            let names = font.GetFontFamily()?.GetFamilyNames()?;
            let mut name = vec![0; names.GetStringLength(0)? as usize + 1];
            names.GetString(0, &mut name)?;
            name.pop();
            let face = font.CreateFontFace()?;
            let mut metrics = DWRITE_FONT_METRICS::default();
            font.cast::<IDWriteFont>()?.GetMetrics(&mut metrics);
            let unit = f32::from(metrics.designUnitsPerEm.max(1));
            let (ascent, descent, gap) = heights(&face).unwrap_or((
                f32::from(metrics.ascent),
                f32::from(metrics.descent),
                f32::from(metrics.lineGap),
            ));
            Ok(Self {
                collection,
                family: HSTRING::from_wide(&name),
                weight: font.GetWeight(),
                style: font.GetStyle(),
                stretch: font.GetStretch(),
                line: (ascent + descent + gap) / unit,
                ascent: ascent / unit,
            })
        }
    }
}

/// How far letters go up and down, and the room between two lines. Fonts say this more than once, with different
/// numbers, and DirectWrite would not take the ones that Wallpaper Engine does.
fn heights(face: &IDWriteFontFace3) -> Option<(f32, f32, f32)> {
    let number = |table: &[u8], at: usize| Some(f32::from(i16::from_be_bytes(*table.get(at..)?.first_chunk()?)));
    let flags = |table: &[u8]| Some(u16::from_be_bytes(*table.get(62..)?.first_chunk()?));
    let modern = with_table(face, b"OS/2", |table| {
        let marked = flags(table)? & 0x80 != 0;
        marked.then_some((number(table, 68)?, -number(table, 70)?, number(table, 72)?))
    });
    let old = || with_table(face, b"hhea", |table| Some((number(table, 4)?, -number(table, 6)?, number(table, 8)?)));
    modern.flatten().or_else(|| old().flatten()).filter(|(ascent, descent, _)| ascent + descent > 0.0)
}

fn with_table<T>(face: &IDWriteFontFace3, name: &[u8; 4], read: impl FnOnce(&[u8]) -> T) -> Option<T> {
    let (mut data, mut size) = (std::ptr::null_mut(), 0);
    let (mut context, mut exists) = (std::ptr::null_mut(), BOOL::default());
    unsafe {
        face.TryGetFontTable(u32::from_le_bytes(*name), &mut data, &mut size, &mut context, &mut exists).ok()?;
        let result = exists.as_bool().then(|| read(std::slice::from_raw_parts(data.cast(), size as usize)));
        face.ReleaseFontTable(context);
        result
    }
}

impl Run {
    /// Copies what DirectWrite only shows for a moment.
    unsafe fn copy(run: &DWRITE_GLYPH_RUN, x: f32, y: f32) -> Option<Self> {
        let count = run.glyphCount as usize;
        let face = run.fontFace.as_ref()?.clone();
        let list = |start: *const f32| match start.is_null() {
            true => vec![0.0; count],
            false => unsafe { std::slice::from_raw_parts(start, count) }.to_vec(),
        };
        let offsets = match run.glyphOffsets.is_null() {
            true => vec![DWRITE_GLYPH_OFFSET::default(); count],
            false => unsafe { std::slice::from_raw_parts(run.glyphOffsets, count) }.to_vec(),
        };
        (count > 0).then(|| Self {
            face,
            size: run.fontEmSize,
            glyphs: unsafe { std::slice::from_raw_parts(run.glyphIndices, count) }.to_vec(),
            advances: list(run.glyphAdvances),
            offsets,
            sideways: run.isSideways.as_bool(),
            level: run.bidiLevel,
            x,
            y,
            color: None,
        })
    }

    /// The outlines of the letters, enlarged by a factor and with the start of the run in the origin.
    fn outline(&self, scale: f32) -> windows::core::Result<Outline> {
        self.with(scale, |run| {
            Outline::collect(|sink| unsafe {
                let (advances, offsets) = (Some(run.glyphAdvances), Some(run.glyphOffsets));
                let (count, sideways, backwards) = (run.glyphCount, run.isSideways.as_bool(), run.bidiLevel % 2 != 0);
                let glyphs = run.glyphIndices;
                self.face.GetGlyphRunOutline(
                    run.fontEmSize,
                    glyphs,
                    advances,
                    offsets,
                    count,
                    sideways,
                    backwards,
                    sink,
                )
            })
        })
    }

    /// Hands the letters to DirectWrite, enlarged by a factor.
    fn with<T>(&self, scale: f32, action: impl FnOnce(&DWRITE_GLYPH_RUN) -> T) -> T {
        let advances: Vec<_> = self.advances.iter().map(|advance| advance * scale).collect();
        let offsets = self.offsets.iter().map(|offset| DWRITE_GLYPH_OFFSET {
            advanceOffset: offset.advanceOffset * scale,
            ascenderOffset: offset.ascenderOffset * scale,
        });
        let offsets: Vec<_> = offsets.collect();
        let mut run = DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(self.face.clone())),
            fontEmSize: self.size * scale,
            glyphCount: self.glyphs.len() as u32,
            glyphIndices: self.glyphs.as_ptr(),
            glyphAdvances: advances.as_ptr(),
            glyphOffsets: offsets.as_ptr(),
            isSideways: self.sideways.into(),
            bidiLevel: self.level,
        };
        let result = action(&run);
        // SAFETY: nobody uses the run after this.
        unsafe { ManuallyDrop::drop(&mut run.fontFace) };
        result
    }
}

impl Lines {
    /// Draws the text with a number of pixels for each unit of the scene. The first picture has everything that takes
    /// the color of the layer, and the second one has emoji. What is empty is left out.
    pub fn draw(&self, scale: f32) -> Result<[Option<Raster>; 2]> {
        let scale = self.limit(scale);
        let (colored, plain) = self.covers(scale)?.into_iter().partition::<Vec<_>, _>(|(_, color)| color.is_some());
        let plain = join(&plain, scale, 1, over);
        let colored = join(&colored, scale, 4, |pixel, cover, color| {
            let [red, green, blue, alpha] = color.unwrap_or([1.0; 4]);
            let front = cover * alpha;
            let back = f32::from(pixel[3]) / 255.0 * (1.0 - front);
            let whole = front + back;
            for (part, new) in pixel.iter_mut().zip([red, green, blue]) {
                let old = f32::from(*part) / 255.0;
                *part = ((new * front + old * back) / whole.max(1e-6) * 255.0).round() as u8;
            }
            pixel[3] = (whole * 255.0).round() as u8;
        });
        Ok([plain, colored])
    }

    /// Draws how far each pixel is from the nearest edge of a letter, up to `margin` pixels. With that a shader can
    /// make letters thicker or softer. The middle between black and white is the edge.
    pub fn draw_distances(&self, scale: f32, margin: usize) -> Result<Option<Raster>> {
        let scale = self.limit(scale);
        let covers = self.covers(scale)?;
        let covers: Vec<_> = covers.into_iter().filter(|(_, color)| color.is_none()).collect();
        let Some(all) = join(&covers, scale, 1, over) else { return Ok(None) };
        let cover = Cover {
            left: (all.area[0] * scale).round() as i32,
            top: (all.area[1] * scale).round() as i32,
            width: all.width as usize,
            height: all.height as usize,
            values: all.pixels.iter().map(|&pixel| f32::from(pixel) / 255.0).collect(),
        };
        let far = cover.distances(margin);
        let range = 2.0 * margin as f32;
        let gray = |distance: &f32| (((distance / range + 0.5).clamp(0.0, 1.0)) * 255.0).round() as u8;
        let pixels = far.values.iter().map(gray).flat_map(|gray| [gray, gray, gray, 255]).collect();
        let (right, bottom) = (far.left + far.width as i32, far.top + far.height as i32);
        let area = [far.left, far.top, right, bottom].map(|edge| edge as f32 / scale);
        Ok(Some(Raster { area, width: far.width as u32, height: far.height as u32, pixels }))
    }

    /// The largest number of pixels for one unit that still fits into a picture.
    pub fn limit(&self, scale: f32) -> f32 {
        scale.min(LONGEST / self.size[0].max(self.size[1]).max(1.0))
    }

    fn covers(&self, scale: f32) -> Result<Vec<(Cover, Option<[f32; 4]>)>> {
        let mut covers = Vec::with_capacity(self.runs.len());
        for run in &self.runs {
            let outline = run.outline(scale).map_err(|error| format!("the text cannot be drawn: {error}"))?;
            covers.extend(outline.fill(run.x * scale, run.y * scale).map(|cover| (cover, run.color)));
        }
        Ok(covers)
    }
}

/// Covers a bit more of a pixel.
fn over(pixel: &mut [u8], cover: f32, _: Option<[f32; 4]>) {
    let old = f32::from(pixel[0]);
    pixel[0] = (old + cover * (255.0 - old)).round() as u8;
}

/// Puts pieces together to one picture, with an empty edge around it so that it can be moved by parts of a pixel.
fn join(
    pieces: &[(Cover, Option<[f32; 4]>)],
    scale: f32,
    bytes: usize,
    put: impl Fn(&mut [u8], f32, Option<[f32; 4]>),
) -> Option<Raster> {
    let covers = || pieces.iter().map(|(cover, _)| cover);
    let left = covers().map(|cover| cover.left).min()? - 1;
    let top = covers().map(|cover| cover.top).min()? - 1;
    let right = covers().map(|cover| cover.left + cover.width as i32).max()? + 1;
    let bottom = covers().map(|cover| cover.top + cover.height as i32).max()? + 1;
    let (width, height) = ((right - left) as usize, (bottom - top) as usize);
    if width > 16384 || height > 16384 {
        return None;
    }
    let mut pixels = vec![0; width * height * bytes];
    for (cover, color) in pieces {
        for (number, values) in cover.values.chunks_exact(cover.width).enumerate() {
            let start = ((cover.top - top) as usize + number) * width + (cover.left - left) as usize;
            let line = &mut pixels[start * bytes..(start + cover.width) * bytes];
            for (pixel, &value) in line.chunks_exact_mut(bytes).zip(values) {
                if value > 0.0 {
                    put(pixel, value, *color);
                }
            }
        }
    }
    let area = [left, top, right, bottom].map(|edge| edge as f32 / scale);
    Some(Raster { area, width: width as u32, height: height as u32, pixels })
}

/// Keeps the letters that a layout wants to have drawn.
#[implement(IDWriteTextRenderer)]
struct Collector(Rc<RefCell<Vec<Run>>>);

#[allow(non_snake_case)]
impl IDWritePixelSnapping_Impl for Collector_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const c_void) -> windows::core::Result<BOOL> {
        Ok(true.into())
    }

    fn GetCurrentTransform(&self, _: *const c_void, transform: *mut DWRITE_MATRIX) -> windows::core::Result<()> {
        // SAFETY: DirectWrite gives a place for the result.
        unsafe { *transform = DWRITE_MATRIX { m11: 1.0, m22: 1.0, ..Default::default() } };
        Ok(())
    }

    fn GetPixelsPerDip(&self, _: *const c_void) -> windows::core::Result<f32> {
        Ok(1.0)
    }
}

#[allow(non_snake_case)]
impl IDWriteTextRenderer_Impl for Collector_Impl {
    fn DrawGlyphRun(
        &self,
        _: *const c_void,
        x: f32,
        y: f32,
        _: DWRITE_MEASURING_MODE,
        run: *const DWRITE_GLYPH_RUN,
        _: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _: Ref<IUnknown>,
    ) -> windows::core::Result<()> {
        // SAFETY: the run is valid during this call.
        self.0.borrow_mut().extend(unsafe { Run::copy(&*run, x, y) });
        Ok(())
    }

    fn DrawUnderline(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: *const DWRITE_UNDERLINE,
        _: Ref<IUnknown>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn DrawStrikethrough(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: *const DWRITE_STRIKETHROUGH,
        _: Ref<IUnknown>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn DrawInlineObject(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: Ref<IDWriteInlineObject>,
        _: BOOL,
        _: BOOL,
        _: Ref<IUnknown>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn arrange(writing: Writing) -> Lines {
        let writing = Writing { font: "systemfont_arial".to_owned(), point_size: 32.0, ..writing };
        let (lines, problem) = Fonts::new().unwrap().arrange(&Files::assets(Path::new("")), &writing).unwrap();
        assert_eq!(problem, None);
        lines
    }

    fn text(text: &str) -> Writing {
        Writing { text: text.to_owned(), ..Writing::default() }
    }

    #[test]
    fn measures_like_wallpaper_engine() {
        // These sizes are from a scene that Wallpaper Engine saved.
        for (words, width) in [("Text Layer", 615.0), ("222", 215.0), ("|", 23.0), ("UCP :", 341.0)] {
            let [across, down] = arrange(text(words)).size;
            assert!((across - width).abs() <= 2.0 && (down - 153.0).abs() <= 1.0, "{words}: {across} x {down}");
        }
    }

    #[test]
    fn breaks_and_cuts_lines() {
        let one = arrange(text("a word and another word"));
        let limited = Writing { limit_width: true, max_width: 800.0, ..text("a word and another word") };
        let two = arrange(limited.clone());
        assert!(two.size[0] <= 802.0 && (two.size[1] - 2.0 * one.size[1]).abs() < 1.0, "{:?}", two.size);
        let cut = arrange(Writing { limit_rows: true, max_rows: 1, ellipsis: true, ..limited });
        assert!(cut.size[0] <= 802.0 && cut.size[1] == one.size[1], "{:?}", cut.size);
        let letters: usize = cut.runs.iter().map(|run| run.glyphs.len()).sum();
        assert!((8..20).contains(&letters), "{letters}");
        let first = arrange(Writing { limit_rows: true, max_rows: 1, ..text("a\nb\nc") });
        assert_eq!(first.size[1], one.size[1]);
    }

    #[test]
    fn draws_letters_and_emoji() {
        let lines = arrange(text("I😀"));
        let [plain, colored] = lines.draw(0.5).unwrap();
        let plain = plain.unwrap();
        assert_eq!(plain.pixels.len(), (plain.width * plain.height) as usize);
        assert!(plain.pixels.contains(&255));
        // The letter has nothing to its left except the empty edge.
        assert!(plain.area[0] > -5.0 && plain.area[2] < lines.size[0] / 2.0, "{:?}", plain.area);
        let colored = colored.unwrap();
        assert_eq!(colored.pixels.len(), (colored.width * colored.height * 4) as usize);
        let yellow = |pixel: &[u8]| pixel[0] > 200 && pixel[1] > 150 && pixel[2] < 120 && pixel[3] == 255;
        assert!(colored.pixels.chunks(4).any(yellow));
        assert!(arrange(text("")).draw(1.0).unwrap().iter().all(Option::is_none));
    }

    #[test]
    fn draws_distances() {
        let raster = arrange(text("I")).draw_distances(1.0, 8).unwrap().unwrap();
        let at = |x: u32, y: u32| raster.pixels[((y * raster.width + x) * 4) as usize];
        assert_eq!((at(0, 0), at(0, raster.height / 2)), (0, 0));
        assert!(at(raster.width / 2, raster.height / 2) > 200);
    }

    #[test]
    fn draws_large_letters() {
        let lines = arrange(Writing { spacing: [4.0, 0.0], ..text("Wg") });
        let [plain, _] = lines.draw(8.0).unwrap();
        let plain = plain.unwrap();
        assert!(plain.width > 1500 && plain.height > 950, "{} x {}", plain.width, plain.height);
        assert!(plain.pixels.contains(&255));
    }
}
