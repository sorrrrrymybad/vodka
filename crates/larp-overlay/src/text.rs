//! Archivo, the launcher's typeface: measuring, wrapping and drawing.
//!
//! VODKA custom: every text is translated ([`crate::i18n::tr`]) before it is
//! measured, wrapped, cut or drawn, and a character Archivo lacks is drawn
//! from Noto Sans CJK (Simplified or Traditional, as the language is).
//! Chinese lines break between characters.

use crate::canvas::Canvas;
use crate::geometry::Point;
use crate::i18n::{self, Lang};
use crate::theme::Rgb;
use ab_glyph::{Font, FontRef, GlyphId, point};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::LazyLock;

/// The instances of Archivo the overlays use (weight, width).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    /// 500, 100%: running text.
    Regular,
    /// 600, 100%: values.
    SemiBold,
    /// 700, 100%: group titles.
    Bold,
    /// 800, 108%: headings.
    Heading,
    /// Italic 800, 112%: tabs and units.
    ItalicBold,
    /// Italic 900, 118%: the mark and the large figures.
    ItalicBlack,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    pub face: Face,
    /// The em size, in design units.
    pub size: f32,
}

impl TextStyle {
    pub const fn new(face: Face, size: f32) -> Self {
        Self { face, size }
    }
}

// Verified against every instance by make-fonts.py.
const EM: f32 = 1000.0;
const CAP_HEIGHT: f32 = 686.0;

// The six instances of Archivo, then the Chinese fonts (SC Medium, SC Bold,
// TC Medium, TC Bold); a glyph's font is its index here.
static FONTS: LazyLock<[FontRef<'static>; 10]> = LazyLock::new(|| {
    let files: [&[u8]; 10] = [
        include_bytes!("../assets/Regular.ttf"),
        include_bytes!("../assets/SemiBold.ttf"),
        include_bytes!("../assets/Bold.ttf"),
        include_bytes!("../assets/Heading.ttf"),
        include_bytes!("../assets/ItalicBold.ttf"),
        include_bytes!("../assets/ItalicBlack.ttf"),
        include_bytes!("../assets/cjk/NotoSansSC-Medium.otf"),
        include_bytes!("../assets/cjk/NotoSansSC-Bold.otf"),
        include_bytes!("../assets/cjk/NotoSansTC-Medium.otf"),
        include_bytes!("../assets/cjk/NotoSansTC-Bold.otf"),
    ];
    files.map(|bytes| FontRef::try_from_slice(bytes).expect("embedded overlay font"))
});

impl Face {
    #[cfg(test)]
    fn font(self) -> &'static FontRef<'static> {
        &FONTS[self as usize]
    }

    /// The index of the Chinese font this face falls back to in `lang`.
    fn cjk(self, lang: Lang) -> u8 {
        let bold = !matches!(self, Face::Regular | Face::SemiBold);
        let region = if lang == Lang::ZhTw { 2 } else { 0 };
        6 + region + u8::from(bold)
    }
}

/// A font's advances and outlines in design units of `EM` per em.
fn per_em(font: &FontRef<'_>) -> f32 {
    EM / font.units_per_em().unwrap_or(EM)
}

enum Mark {
    Glyph { font: u8, glyph: GlyphId },
    Arrow { left: bool },
}

// Accumulate advances in font units. Rounding to output pixels only happens
// at paint time, so changing the output scale cannot change a line break.
#[derive(Clone, Copy)]
struct Pen {
    face: u8,
    cjk: u8,
    unit: f32,
    tracking: f32,
    previous: Option<(u8, GlyphId)>,
    advance: f32,
}

impl Pen {
    fn new(style: TextStyle) -> Self {
        Self {
            face: style.face as u8,
            cjk: style.face.cjk(Lang::current()),
            unit: style.size.max(0.0) / EM,
            tracking: if style.face == Face::ItalicBlack { -0.01 * EM } else { 0.0 },
            previous: None,
            advance: 0.0,
        }
    }

    fn width(&self) -> f32 {
        self.advance * self.unit
    }

    fn push(&mut self, c: char) -> (Mark, f32) {
        if matches!(c, '←' | '→') {
            let x = self.width();
            self.previous = None;
            self.advance += EM;
            return (Mark::Arrow { left: c == '←' }, x);
        }
        let mut font = self.face;
        let mut id = FONTS[usize::from(font)].glyph_id(c);
        if id.0 == 0 {
            let cjk = FONTS[usize::from(self.cjk)].glyph_id(c);
            if cjk.0 == 0 {
                id = FONTS[usize::from(font)].glyph_id('?');
            } else {
                (font, id) = (self.cjk, cjk);
            }
        }
        let face = &FONTS[usize::from(font)];
        if let Some((before, previous)) = self.previous.replace((font, id)) {
            // Archivo's pairs only; the Chinese fonts are set solid.
            let kern = if before == font && font == self.face { face.kern_unscaled(previous, id) } else { 0.0 };
            self.advance += kern + self.tracking;
        }
        let x = self.width();
        self.advance += face.h_advance_unscaled(id) * per_em(face);
        (Mark::Glyph { font, glyph: id }, x)
    }
}

/// The width `text` takes, in design units. Digits are all equally wide,
/// so a changing figure does not move what stands beside it.
pub fn measure(text: &str, style: TextStyle) -> f32 {
    measure_as_is(&i18n::tr(text), style)
}

fn measure_as_is(text: &str, style: TextStyle) -> f32 {
    let mut pen = Pen::new(style);
    for c in text.chars() {
        pen.push(c);
    }
    pen.width()
}

// A line does not end with an opening mark, nor begin with a closing one.
const OPENS: &str = "（「『【《〈“‘([";
const CLOSES: &str = "，。、；：！？）」』】》〉”’…—～％·,.;:!?)]%";

/// Whether a line may break between `before` and `after`, with no space
/// between them: next to a Chinese character, unless a mark holds on.
fn breaks_between(before: char, after: char) -> bool {
    (i18n::is_cjk(before) || i18n::is_cjk(after)) && !OPENS.contains(before) && !CLOSES.contains(after)
}

/// `text` in lines no wider than `width`, broken at spaces and next to
/// Chinese characters. At most `most` lines; the last ends in an ellipsis
/// when text is left over.
pub fn wrap(text: &str, style: TextStyle, width: f32, most: usize) -> Vec<String> {
    let text = i18n::tr(text);
    let mut lines = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() && lines.len() < most && width > 0.0 {
        if lines.len() + 1 == most {
            let line = fit_as_is(rest, style, width);
            if !line.is_empty() {
                lines.push(line);
            }
            break;
        }

        let mut pen = Pen::new(style);
        let mut end = rest.len();
        let mut space = None;
        let mut before = None;
        for (i, c) in rest.char_indices() {
            if c.is_whitespace() || before.is_some_and(|b| breaks_between(b, c)) {
                space = Some(i);
            }
            before = Some(c);
            pen.push(c);
            if pen.width() > width {
                // A single long word can span lines. Never split a UTF-8 character.
                end = space.unwrap_or(i);
                break;
            }
        }
        if end == 0 {
            if measure_as_is("…", style) <= width {
                lines.push("…".to_owned());
            }
            break;
        }
        lines.push(rest[..end].trim_end().to_owned());
        rest = rest[end..].trim_start();
    }
    lines
}

/// `text`, cut with an ellipsis to fit `width`.
pub fn fit(text: &str, style: TextStyle, width: f32) -> String {
    fit_as_is(&i18n::tr(text), style, width)
}

fn fit_as_is(text: &str, style: TextStyle, width: f32) -> String {
    if measure_as_is(text, style) <= width {
        return text.to_owned();
    }
    let mut pen = Pen::new(style);
    let mut cut = None;
    for (i, c) in text.char_indices() {
        let mut ending = pen;
        ending.push('…');
        if ending.width() > width {
            break;
        }
        cut = Some(i);
        pen.push(c);
    }
    cut.map(|end| format!("{}…", text[..end].trim_end())).unwrap_or_default()
}

/// The baseline that centres capitals and digits of `style` on `middle`.
pub fn baseline(middle: f32, style: TextStyle) -> f32 {
    middle + style.size * (CAP_HEIGHT / EM * 0.5)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    font: u8,
    size_bits: u32,
    glyph: GlyphId,
    quarter: u8,
}

#[derive(Default)]
struct Mask {
    left: i32,
    top: i32,
    width: usize,
    coverage: Vec<u8>,
}

impl Mask {
    fn rasterize(key: Key) -> Self {
        let font = &FONTS[usize::from(key.font)];
        // ab_glyph's scale is ascent minus descent, not the em size.
        let scale = f32::from_bits(key.size_bits) * font.height_unscaled() * per_em(font) / EM;
        let glyph = key.glyph.with_scale_and_position(scale, point(f32::from(key.quarter) * 0.25, 0.0));
        let Some(outline) = font.outline_glyph(glyph) else {
            return Self::default(); // Spaces.
        };
        let bounds = outline.px_bounds();
        let width = bounds.width() as usize;
        let mut coverage = vec![0; width * bounds.height() as usize];
        outline.draw(|x, y, alpha| {
            coverage[y as usize * width + x as usize] = (alpha * 255.0).round() as u8;
        });
        Self { left: bounds.min.x as i32, top: bounds.min.y as i32, width, coverage }
    }

    fn paint(&self, canvas: &mut Canvas, x: i32, y: i32, colour: Rgb) {
        if self.width == 0 {
            return;
        }
        if canvas.translucent() {
            for (dy, row) in self.coverage.chunks_exact(self.width).enumerate() {
                let row_y = y.saturating_add(self.top + dy as i32);
                for (dx, &alpha) in row.iter().enumerate() {
                    if alpha != 0 {
                        canvas.back_glyph(x + self.left + dx as i32, row_y, alpha);
                    }
                }
            }
        }
        for (dy, row) in self.coverage.chunks_exact(self.width).enumerate() {
            let row_y = y.saturating_add(self.top + dy as i32);
            for (dx, &alpha) in row.iter().enumerate() {
                if alpha != 0 {
                    canvas.blend(x + self.left + dx as i32, row_y, colour, f32::from(alpha) / 255.0);
                }
            }
        }
    }
}

// The drawing worker reuses masks across panels and colours. Bound both
// memory at high resolutions and the number of tiny masks after resizes.
#[derive(Default)]
struct Cache {
    masks: HashMap<Key, Mask>,
    order: VecDeque<Key>,
    bytes: usize,
}

impl Cache {
    fn paint(&mut self, key: Key, canvas: &mut Canvas, x: i32, y: i32, colour: Rgb) {
        if let Some(mask) = self.masks.get(&key) {
            mask.paint(canvas, x, y, colour);
            return;
        }
        let mask = Mask::rasterize(key);
        mask.paint(canvas, x, y, colour);
        while self.order.len() >= 4096 || self.bytes + mask.coverage.len() > 4 * 1024 * 1024 {
            let Some(old) = self.order.pop_front() else { return };
            self.bytes -= self.masks.remove(&old).unwrap().coverage.len();
        }
        self.bytes += mask.coverage.len();
        self.order.push_back(key);
        self.masks.insert(key, mask);
    }
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::default();
}

// Archivo Latin has ↑ and ↓ only. Match their shaft and flared tip.
fn arrow(canvas: &mut Canvas, at: Point, size: f32, left: bool, colour: Rgb) {
    let shape = [(0.04, -0.04), (0.77, -0.04), (0.71, -0.18), (0.76, -0.18),
                 (0.96, 0.0), (0.76, 0.18), (0.71, 0.18), (0.77, 0.04), (0.04, 0.04)];
    let points = shape.map(|(x, y)| {
        let x = if left { 1.0 - x } else { x };
        Point::new(at.x + x * size, at.y + (y - CAP_HEIGHT / EM * 0.5) * size)
    });
    canvas.polygon(&points, colour);
}

/// Draws `text` with its baseline's left end at `at`; its width.
pub(crate) fn draw(canvas: &mut Canvas, at: Point, text: &str, style: TextStyle, colour: Rgb) -> f32 {
    let text = i18n::tr(text);
    let text = text.as_ref();
    let scale = canvas.scale();
    let pixels = style.size * scale;
    // Reject invalid sizes before allocating raster buffers.
    if !(pixels > 0.0 && pixels <= 1024.0 && at.x.is_finite() && at.y.is_finite()) {
        return measure_as_is(text, style);
    }
    let y = (at.y * scale).round() as i32;
    let mut pen = Pen::new(style);
    CACHE.with_borrow_mut(|cache| {
        for c in text.chars() {
            let (mark, offset) = pen.push(c);
            let x = at.x + offset;
            match mark {
                Mark::Glyph { font, glyph } => {
                    let quarters = (x * scale * 4.0).round() as i32;
                    let key = Key {
                        font,
                        size_bits: pixels.to_bits(),
                        glyph,
                        quarter: quarters.rem_euclid(4) as u8,
                    };
                    cache.paint(key, canvas, quarters.div_euclid(4), y, colour);
                }
                Mark::Arrow { left } => arrow(canvas, Point::new(x, at.y), style.size, left, colour),
            }
        }
    });
    pen.width()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Size;
    use Face::*;

    const FACES: [Face; 6] = [Regular, SemiBold, Bold, Heading, ItalicBold, ItalicBlack];
    const BODY: TextStyle = TextStyle::new(Regular, 14.5);
    const WHITE: Rgb = Rgb([255; 3]);

    #[test]
    fn numbers_stay_put_and_letters_kern() {
        for face in FACES {
            let style = TextStyle::new(face, 15.5);
            for digit in 0..=9 {
                assert_eq!(measure(&format!("1{digit}.7 ms"), style), measure("10.7 ms", style));
            }
            assert!(measure("To", style) < measure("T", style) + measure("o", style));
            for c in "×°…’“”–↑↓".chars() {
                assert_ne!(face.font().glyph_id(c).0, 0);
            }
        }
    }

    #[test]
    fn draw_keeps_design_advances_at_every_scale() {
        let sample = "AV 61 FPS ↑↓←→ 1280×720 65° café…";
        for scale in [0.82, 1.0, 1.375, 3.0] {
            let mut canvas = Canvas::new(Size::new(320.0, 64.0), scale, Rgb::default());
            for face in FACES {
                for size in [0.25, 13.5, 50.0, 128.0] {
                    let style = TextStyle::new(face, size);
                    let at = Point::new(-0.25, baseline(24.0, style));
                    assert_eq!(canvas.text(at, sample, style, WHITE), measure(sample, style));
                }
            }
        }
    }

    #[test]
    fn capitals_and_digits_centre_on_the_requested_row() {
        for face in FACES {
            let style = TextStyle::new(face, 32.0);
            let mut canvas = Canvas::new(Size::new(80.0, 48.0), 1.0, Rgb::default());
            canvas.text(Point::new(5.0, baseline(24.0, style)), "H0", style, WHITE);
            let picture = canvas.finish(0.0);
            let mut ink = picture.pixels.chunks_exact(80).enumerate()
                .filter(|(_, row)| row.iter().any(|p| p[0] > 127));
            let top = ink.next().unwrap().0;
            let bottom = ink.next_back().unwrap().0 + 1;
            assert!((top + bottom).abs_diff(48) <= 2);
        }
    }

    #[test]
    fn wrap_and_fit_respect_both_limits() {
        let width = measure("GPU in use", BODY);
        assert_eq!(wrap("GPU in use now", BODY, width, 2), ["GPU in use", "now"]);
        let lines = wrap("GPU in use with frame generation enabled", BODY, width, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with('…'));
        assert!(lines.iter().all(|line| measure(line, BODY) <= width));
        let word = "résolution×résolution";
        let lines = wrap(word, BODY, width, 10);
        assert_eq!(lines.concat(), word);
        assert!(lines.iter().all(|line| measure(line, BODY) <= width));
        assert_eq!(fit("café now", BODY, measure("café…", BODY)), "café…");
        assert_eq!(fit(word, BODY, measure("…", BODY)), "…");
        assert_eq!(fit("GPU", BODY, 0.5), "");
        assert!(wrap("GPU", BODY, width, 0).is_empty());
    }

    #[test]
    fn empty_text_and_visible_fallbacks() {
        assert_eq!(measure("", BODY), 0.0);
        assert!(fit("", BODY, 20.0).is_empty());
        assert!(wrap("", BODY, 20.0, 1).is_empty());
        let render = |text| {
            let mut canvas = Canvas::new(Size::new(30.0, 30.0), 1.0, Rgb::default());
            canvas.text(Point::new(5.0, 20.0), text, BODY, WHITE);
            canvas.finish(0.0).pixels
        };
        assert_eq!(render("🐈"), render("?"));
        assert_ne!(render("🐈"), render(""));
        assert_ne!(render("←"), render("→"));
        assert_ne!(render("→"), render("?"));
    }

    // VODKA custom: the Chinese text.
    #[test]
    fn every_character_of_the_translations_has_a_glyph() {
        for lang in [Lang::ZhCn, Lang::ZhTw] {
            for face in FACES {
                let cjk = &FONTS[usize::from(face.cjk(lang))];
                for &(en, to) in crate::i18n::strings(lang) {
                    for c in to.chars() {
                        assert!(
                            face.font().glyph_id(c).0 != 0 || cjk.glyph_id(c).0 != 0,
                            "{lang:?} {en}: no glyph for {c:?} (U+{:04X}); run assets/make-cjk-fonts.py",
                            c as u32
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn text_is_measured_and_drawn_as_translated() {
        let render = |text: &str| {
            let mut canvas = Canvas::new(Size::new(160.0, 30.0), 1.0, Rgb::default());
            let width = canvas.text(Point::new(5.0, 20.0), text, BODY, WHITE);
            (width, canvas.finish(0.0).pixels)
        };
        crate::i18n::with_lang(Lang::ZhCn, || {
            assert_eq!(measure("Reset to default", BODY), measure_as_is("恢复默认", BODY));
            assert_eq!(render("Reset to default"), render("恢复默认"));
            assert_eq!(fit("Reset to default", BODY, 1000.0), "恢复默认");
            // Simplified and Traditional glyphs come from their own fonts.
            assert_ne!(Face::Regular.cjk(Lang::ZhCn), Face::Regular.cjk(Lang::ZhTw));
        });
        assert_eq!(measure("Reset to default", BODY), measure_as_is("Reset to default", BODY));
    }

    #[test]
    fn chinese_breaks_between_characters_but_not_before_closing_marks() {
        crate::i18n::with_lang(Lang::ZhCn, || {
            let text = "显存不足时先降低此项。每降一级，流式纹理的分辨率减半。";
            for chars in 3..12 {
                let width = measure("显", BODY) * chars as f32 + 0.5;
                let lines = wrap(text, BODY, width, 20);
                assert_eq!(lines.concat(), text, "{chars}");
                assert!(lines.iter().all(|l| measure(l, BODY) <= width), "{lines:?}");
                assert!(lines.iter().skip(1).all(|l| !l.starts_with(['，', '。'])), "{lines:?}");
            }
            // Between Chinese and a Latin word, too.
            let lines = wrap("需要 RTX 显卡和超分辨率", BODY, measure("需要 RTX 显卡", BODY) + 0.5, 3);
            assert_eq!(lines, ["需要 RTX 显卡", "和超分辨率"]);
        });
    }

    #[test]
    fn key_caps_name_keys_untranslated() {
        crate::i18n::with_lang(Lang::ZhCn, || {
            assert_eq!(crate::i18n::tr("Space"), "空格");
            assert_eq!(crate::i18n::verbatim(|| measure("Space", BODY)), measure_as_is("Space", BODY));
        });
    }
}
