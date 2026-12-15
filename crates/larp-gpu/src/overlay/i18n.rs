//! The languages the panels' text is drawn in: English, Simplified Chinese
//! and Traditional Chinese, in the language the layer runs in
//! ([`Lang::current`]: `VODKA_OVERLAY_LANG`, which the launcher sets from its
//! own language unless that is the system's, else the system's). The Chinese glyphs the text is drawn
//! with are in [`super::font`].
//!
//! The panels are built in English, as upstream builds them, and translated
//! as they are drawn ([`super::raster`]): each span's text is looked up by
//! its English text ([`tr_in`]). The code that builds a panel stays as it is
//! upstream; a text with no translation, or whose translation does not fit
//! the room the English had, is drawn in English ([`fit`]). Text that a
//! panel breaks into lines is translated before it is broken (`wrap` in the
//! settings menu), since its lines are no longer whole sentences.
//!
//! A table text may hold `{name}` placeholders for values the panel fills
//! in; the values are translated on their own where the table has them.
//! Several sentences in one span are translated one by one.

mod zh_cn;
mod zh_tw;

use std::borrow::Cow;
use std::sync::OnceLock;

/// A language the panels' text is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    /// Simplified Chinese (简体中文).
    ZhCn,
    /// Traditional Chinese (繁體中文).
    ZhTw,
}

impl Lang {
    /// The language `name` stands for, as the launcher writes it: `en`,
    /// `zh-CN` or `zh-TW` (a `_` or a case apart, and `zh-Hans`, `zh-Hant`,
    /// `zh-HK` and `zh-MO`, do as well).
    pub fn parse(name: &str) -> Option<Lang> {
        let name = name.trim().to_ascii_lowercase().replace('_', "-");
        match name.as_str() {
            "en" | "en-us" | "en-gb" => Some(Lang::En),
            "zh" | "zh-cn" | "zh-hans" | "zh-sg" => Some(Lang::ZhCn),
            "zh-tw" | "zh-hant" | "zh-hk" | "zh-mo" => Some(Lang::ZhTw),
            _ => None,
        }
    }

    /// The language the panels are drawn in: the one `VODKA_OVERLAY_LANG`
    /// (or the older `LARP_OVERLAY_LANG`; `LARP_` names are upstream's) names, else the one the system's own interface is in if it is
    /// Chinese, else English.
    pub fn current() -> Lang {
        *CURRENT.get_or_init(|| {
            let name = std::env::var("VODKA_OVERLAY_LANG")
                .or_else(|_| std::env::var("LARP_OVERLAY_LANG"))
                .unwrap_or_default();
            if name.is_empty() || name.eq_ignore_ascii_case("auto") {
                system().unwrap_or(Lang::En)
            } else {
                // A non-Chinese launcher selection must not inherit a Chinese OS locale.
                Lang::parse(&name).unwrap_or(Lang::En)
            }
        })
    }
}

static CURRENT: OnceLock<Lang> = OnceLock::new();

/// The language the system's own interface is in, if it is Chinese.
#[cfg(windows)]
fn system() -> Option<Lang> {
    use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;

    // SAFETY: it takes nothing and returns the user's interface language.
    let id = unsafe { GetUserDefaultUILanguage() };
    // A language identifier: the low ten bits are the language (0x04 is
    // Chinese), the next six the variant (1 Taiwan, 2 mainland China,
    // 3 Hong Kong, 4 Singapore, 5 Macau).
    (id & 0x3FF == 0x04).then(|| match (id >> 10) & 0x3F {
        0x02 | 0x04 => Lang::ZhCn,
        _ => Lang::ZhTw,
    })
}

/// The language the system's own interface is in, if it is Chinese.
#[cfg(not(windows))]
fn system() -> Option<Lang> {
    None
}

/// The table of `lang`, by English text; empty for English.
pub(crate) fn strings(lang: Lang) -> &'static [(&'static str, &'static str)] {
    match lang {
        Lang::En => &[],
        Lang::ZhCn => zh_cn::STRINGS,
        Lang::ZhTw => zh_tw::STRINGS,
    }
}

/// A table text with placeholders: the literal text around and between
/// them (one more piece than names), and its translation.
struct Template {
    pieces: Vec<&'static str>,
    names: Vec<&'static str>,
    to: &'static str,
}

/// The literal pieces and placeholder names of `text`; `None` if it has
/// no placeholder, or two with nothing between them (which no text could
/// tell apart).
fn split_template(text: &'static str) -> Option<(Vec<&'static str>, Vec<&'static str>)> {
    let (mut pieces, mut names) = (Vec::new(), Vec::new());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let close = open + rest[open..].find('}')?;
        pieces.push(&rest[..open]);
        names.push(&rest[open + 1..close]);
        rest = &rest[close + 1..];
    }
    pieces.push(rest);
    let inner_empty = pieces.len() > 2 && pieces[1..pieces.len() - 1].iter().any(|p| p.is_empty());
    (!names.is_empty() && !inner_empty).then_some((pieces, names))
}

/// The table's texts with placeholders, the most literal text first so
/// that the most specific one is tried first.
fn templates(lang: Lang) -> &'static [Template] {
    static CN: OnceLock<Vec<Template>> = OnceLock::new();
    static TW: OnceLock<Vec<Template>> = OnceLock::new();
    let cell = match lang {
        Lang::En => return &[],
        Lang::ZhCn => &CN,
        Lang::ZhTw => &TW,
    };
    cell.get_or_init(|| {
        let mut all: Vec<Template> = strings(lang)
            .iter()
            .filter_map(|&(en, to)| split_template(en).map(|(pieces, names)| Template { pieces, names, to }))
            .collect();
        all.sort_by_key(|t| std::cmp::Reverse(t.pieces.iter().map(|p| p.len()).sum::<usize>()));
        all
    })
}

/// Whether a value in a placeholder may be `text`: a part of one sentence.
fn value_ok(text: &str) -> bool {
    !text.trim().is_empty() && !text.contains('\n') && !text.contains(". ")
}

/// The values `template` takes to make `text`, in the order of its names.
fn capture<'a>(template: &Template, text: &'a str) -> Option<Vec<&'a str>> {
    let first = template.pieces[0];
    let last = template.pieces[template.pieces.len() - 1];
    if text.len() < first.len() + last.len() || !text.starts_with(first) || !text.ends_with(last) {
        return None;
    }
    let body = &text[first.len()..text.len() - last.len()];
    let mut values = Vec::with_capacity(template.names.len());
    let mut at = 0;
    for piece in &template.pieces[1..template.pieces.len() - 1] {
        // The values before the last are as short as they can be.
        let found = body[at..].find(piece)?;
        values.push(&body[at..at + found]);
        at += found + piece.len();
    }
    values.push(&body[at..]);
    values.iter().all(|v| value_ok(v)).then_some(values)
}

/// `text` (with no space around it) in `lang`, if the table has it.
fn translate(lang: Lang, text: &str, depth: u8) -> Option<String> {
    let table = strings(lang);
    if let Ok(at) = table.binary_search_by(|&(en, _)| en.cmp(text)) {
        return Some(table[at].1.to_owned());
    }
    if depth > 3 {
        return None;
    }
    for template in templates(lang) {
        if let Some(values) = capture(template, text) {
            let mut out = String::with_capacity(template.to.len() + text.len());
            let mut rest = template.to;
            while let Some(open) = rest.find('{') {
                let Some(close) = rest[open..].find('}').map(|c| open + c) else { break };
                out.push_str(&rest[..open]);
                let name = &rest[open + 1..close];
                match template.names.iter().position(|n| *n == name) {
                    Some(i) => out.push_str(&tr_at(lang, values[i], depth + 1)),
                    None => out.push_str(&rest[open..=close]),
                }
                rest = &rest[close + 1..];
            }
            out.push_str(rest);
            return Some(out);
        }
    }
    sentences(lang, text, depth)
}

/// `text` translated sentence by sentence, if it has more than one and the
/// table has any of them.
fn sentences(lang: Lang, text: &str, depth: u8) -> Option<String> {
    let parts: Vec<&str> = text.split_inclusive(". ").map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    let mut any = false;
    let mut out = String::with_capacity(text.len());
    for part in parts {
        let done = translate(lang, part, depth + 1);
        any |= done.is_some();
        let part = done.unwrap_or_else(|| part.to_owned());
        // Chinese sentences follow one another with no space between.
        if !out.is_empty() && out.ends_with(|c: char| c.is_ascii()) {
            out.push(' ');
        }
        out.push_str(&part);
    }
    any.then_some(out)
}

fn tr_at<'a>(lang: Lang, text: &'a str, depth: u8) -> Cow<'a, str> {
    let core = text.trim();
    if lang == Lang::En || core.is_empty() {
        return Cow::Borrowed(text);
    }
    match translate(lang, core, depth) {
        Some(done) => {
            let start = text.len() - text.trim_start().len();
            let end = text.trim_end().len();
            Cow::Owned(format!("{}{done}{}", &text[..start], &text[end..]))
        }
        None => Cow::Borrowed(text),
    }
}

/// `text` (English, as a panel shows it) in `lang`; itself if the table
/// has no translation of it.
pub fn tr_in(lang: Lang, text: &str) -> Cow<'_, str> {
    tr_at(lang, text, 0)
}

/// `text` in the language the panels are drawn in.
pub fn tr(text: &str) -> Cow<'_, str> {
    tr_in(Lang::current(), text)
}

/// The spans of a row, each its column, its English text and how many
/// columns a character of it takes per column of its width (two for a
/// head's large text), translated where the translation fits: up to the
/// next span to its right, or the panel's edge. A span that ended exactly
/// there keeps its end there. `None` keeps a span as it is.
pub(crate) fn fit(
    lang: Lang,
    spans: &[(u16, &str, u16)],
    columns: u16,
    width: impl Fn(&str) -> u16,
) -> Vec<Option<(u16, String)>> {
    spans
        .iter()
        .map(|&(column, text, scale)| {
            let done = match tr_in(lang, text) {
                Cow::Owned(done) if done != text => done,
                _ => return None,
            };
            let end = spans
                .iter()
                .map(|&(c, _, _)| c)
                .filter(|&c| c > column)
                .min()
                .unwrap_or(columns)
                .min(columns);
            let need = width(&done).saturating_mul(scale);
            if column.saturating_add(need) > end {
                return None;
            }
            let flush = column.saturating_add(width(text).saturating_mul(scale)) == end;
            Some((if flush { end - need } else { column }, done))
        })
        .collect()
}

/// `template` with each `{name}` in it replaced by the argument of that
/// name; a `{name}` it has no argument for stays as it is.
pub fn fill(template: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|at| open + at) else {
            break;
        };
        out.push_str(&rest[..open]);
        match args.iter().find(|(name, _)| *name == &rest[open + 1..close]) {
            Some((_, value)) => out.push_str(&value.to_string()),
            None => out.push_str(&rest[open..=close]),
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names in a text's `{name}` placeholders, in order.
    fn names(text: &str) -> Vec<&str> {
        let mut names = Vec::new();
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            let Some(close) = rest[open..].find('}') else {
                break;
            };
            names.push(&rest[open + 1..open + close]);
            rest = &rest[open + close + 1..];
        }
        names
    }

    /// Both translations have every English text of the other, each with
    /// the same placeholders, in an order a binary search finds them by.
    #[test]
    fn the_translations_have_the_same_texts_and_placeholders() {
        for strings in [zh_cn::STRINGS, zh_tw::STRINGS] {
            assert!(strings.windows(2).all(|w| w[0].0 < w[1].0), "not sorted by English text");
            for &(en, to) in strings {
                assert_eq!(en, en.trim(), "space around {en:?}");
                let mut theirs = names(to);
                let mut ours = names(en);
                theirs.sort_unstable();
                ours.sort_unstable();
                assert_eq!(ours, theirs, "{en}");
            }
        }
        assert_eq!(zh_cn::STRINGS.len(), zh_tw::STRINGS.len());
        for (cn, tw) in zh_cn::STRINGS.iter().zip(zh_tw::STRINGS) {
            assert_eq!(cn.0, tw.0);
            assert!(!cn.1.is_empty() && !tw.1.is_empty(), "{}", cn.0);
        }
    }

    /// Every character of a translation is one the font draws.
    #[test]
    fn the_font_draws_every_character_of_the_translations() {
        for (lang, strings) in [(Lang::ZhCn, zh_cn::STRINGS), (Lang::ZhTw, zh_tw::STRINGS)] {
            for (en, text) in strings {
                for c in text.chars() {
                    assert!(
                        c.is_ascii() || crate::overlay::font::has(c, lang),
                        "{lang:?} {en}: no glyph for {c:?} (U+{:04X})",
                        c as u32
                    );
                }
            }
        }
    }

    #[test]
    fn a_language_is_named_as_the_launcher_names_it() {
        assert_eq!(Lang::parse("en"), Some(Lang::En));
        assert_eq!(Lang::parse("zh-CN"), Some(Lang::ZhCn));
        assert_eq!(Lang::parse("zh_TW"), Some(Lang::ZhTw));
        assert_eq!(Lang::parse(" zh-hant "), Some(Lang::ZhTw));
        assert_eq!(Lang::parse("auto"), None);
        assert_eq!(Lang::parse(""), None);
    }

    #[test]
    fn a_text_without_a_translation_stays_english() {
        assert_eq!(tr_in(Lang::ZhCn, "No such text"), "No such text");
        assert!(matches!(tr_in(Lang::ZhCn, "No such text"), Cow::Borrowed(_)));
        assert_eq!(tr_in(Lang::En, "on"), "on");
        assert_eq!(tr_in(Lang::ZhCn, "on"), "开启");
        assert_eq!(tr_in(Lang::ZhCn, ""), "");
        // The space around a text stays around its translation.
        assert_eq!(tr_in(Lang::ZhCn, "  on "), "  开启 ");
    }

    #[test]
    fn placeholders_take_the_values_the_panel_filled_in() {
        assert_eq!(tr_in(Lang::ZhCn, "90 deg"), "90 度");
        assert_eq!(tr_in(Lang::ZhCn, "CAS failed: no device."), "CAS 失败：no device。");
        assert_eq!(
            tr_in(Lang::ZhCn, "Active (12 upscalings, 3 SR fallbacks)."),
            "已启用（12 次放大，3 次回退到 SR）。"
        );
        // A value the table has is translated as well.
        assert_eq!(tr_in(Lang::ZhCn, "default (on)"), "默认（开启）");
        // Without its literal text, a template does not match.
        assert_eq!(tr_in(Lang::ZhCn, "90 degrees"), "90 degrees");
    }

    #[test]
    fn sentences_are_translated_one_by_one() {
        let text = "DLSS 2x configured, recent average 1.9x. 4x requested, cap 4x.";
        assert_eq!(tr_in(Lang::ZhCn, text), "DLSS 已设为 2x，近期平均 1.9x。请求 4x，上限 4x。");
        // A value never runs into the next sentence.
        let values = capture(
            templates(Lang::ZhCn)
                .iter()
                .find(|t| t.pieces[0] == "DLSS " && t.pieces.last() == Some(&"x."))
                .unwrap(),
            text,
        );
        assert!(values.is_none(), "{values:?}");
        // An untranslated sentence stays English beside a translated one.
        assert_eq!(tr_in(Lang::ZhCn, "No such text. on"), "No such text. 开启");
    }

    #[test]
    fn a_translation_takes_the_room_the_english_had() {
        let width = |t: &str| crate::overlay::columns_in(Lang::ZhCn, t);
        // "开启", "立即" and "关闭" take four columns each.
        let fitted = fit(Lang::ZhCn, &[(0, "on", 1), (10, "No such text", 1), (30, "off", 1)], 40, width);
        assert_eq!(fitted, [Some((0, "开启".to_owned())), None, Some((30, "关闭".to_owned()))]);
        // Too wide for the room to the next span: English.
        let fitted = fit(Lang::ZhCn, &[(0, "now", 1), (3, "x", 1)], 40, width);
        assert_eq!(fitted, [None, None]);
        // A text against the edge stays against it.
        assert_eq!(fit(Lang::ZhCn, &[(37, "off", 1)], 40, width), [None]);
        assert_eq!(fit(Lang::ZhCn, &[(34, "next start", 1)], 44, width), [Some((36, "下次启动".to_owned()))]);
        // A head's large text takes twice the columns.
        assert_eq!(fit(Lang::ZhCn, &[(0, "on", 2), (7, "x", 1)], 40, width), [None, None]);
        assert_eq!(fit(Lang::ZhCn, &[(0, "on", 2), (8, "x", 1)], 40, width)[0], Some((0, "开启".to_owned())));
        assert_eq!(fit(Lang::En, &[(0, "on", 1)], 40, width), [None]);
    }

    #[test]
    fn fill_replaces_the_named_placeholders() {
        assert_eq!(fill("a {one} b {two}", &[("one", &1), ("two", &"x")]), "a 1 b x");
        assert_eq!(fill("{two}{one}", &[("one", &1), ("two", &2)]), "21");
        assert_eq!(fill("no {name} here", &[]), "no {name} here");
        assert_eq!(fill("an {unclosed", &[("unclosed", &1)]), "an {unclosed");
    }
}
