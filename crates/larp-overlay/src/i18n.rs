//! VODKA custom: the languages the overlays' text is drawn in: English,
//! Simplified Chinese and Traditional Chinese, in the language the layer runs
//! in ([`Lang::current`]: `VODKA_OVERLAY_LANG`, which the launcher sets from
//! its own language unless that is the system's, else the system's).
//!
//! The owners build the panels in English, as upstream builds them, and
//! [`crate::text`] translates every text as it measures, wraps, cuts or draws
//! it ([`tr`]): each text is looked up by its English text, so the code that
//! fills a view stays as it is upstream and what is measured is what is
//! drawn. A text with no translation is drawn in English. The Chinese glyphs
//! come from the Noto Sans CJK subsets beside Archivo in `assets/cjk`
//! (`make-cjk-fonts.py` makes them from these tables).
//!
//! A table text may hold `{name}` placeholders for values the panel fills
//! in; the values are translated on their own where the table has them.
//! Several sentences in one text are translated one by one.

mod zh_cn;
mod zh_tw;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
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
        // The crate's tests run in English, whatever the system's language,
        // unless they ask for another.
        #[cfg(test)]
        if let Some(lang) = FORCED.get() {
            return lang;
        }
        if cfg!(test) {
            return Lang::En;
        }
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

#[cfg(test)]
thread_local! {
    static FORCED: Cell<Option<Lang>> = const { Cell::new(None) };
}

/// Runs `f` with the panels drawn in `lang` on this thread.
#[cfg(test)]
pub(crate) fn with_lang<T>(lang: Lang, f: impl FnOnce() -> T) -> T {
    let before = FORCED.replace(Some(lang));
    let out = f();
    FORCED.set(before);
    out
}

/// The language the system's own interface is in, if it is Chinese.
#[cfg(windows)]
fn system() -> Option<Lang> {
    // The one Windows call of the crate, declared here rather than taking
    // windows-sys for it.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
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
            // A template of punctuation alone ("{label}: {value}") only
            // joins texts the table has; it does not turn English Chinese.
            let words = template.pieces.iter().any(|p| p.bytes().any(|b| b.is_ascii_alphabetic()));
            let mut any = words;
            let mut out = String::with_capacity(template.to.len() + text.len());
            let mut rest = template.to;
            while let Some(open) = rest.find('{') {
                let Some(close) = rest[open..].find('}').map(|c| open + c) else { break };
                out.push_str(&rest[..open]);
                let name = &rest[open + 1..close];
                match template.names.iter().position(|n| *n == name) {
                    Some(i) => {
                        let value = tr_at(lang, values[i], depth + 1);
                        any |= matches!(value, Cow::Owned(_));
                        out.push_str(&value);
                    }
                    None => out.push_str(&rest[open..=close]),
                }
                rest = &rest[close + 1..];
            }
            if !any {
                continue;
            }
            out.push_str(rest);
            return Some(out);
        }
    }
    // One sentence the table has without its full stop.
    if let Some(stem) = text.strip_suffix('.').filter(|s| !s.is_empty() && !s.ends_with('.') && !s.contains(". "))
        && let Some(mut done) = translate(lang, stem, depth + 1)
    {
        if !done.ends_with(['。', '！', '？', '.', '!', '?']) {
            done.push('。');
        }
        return Some(done);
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

/// A character that only a translation brings: CJK ideographs, kana and
/// their punctuation, and the fullwidth forms.
pub(crate) fn is_cjk(c: char) -> bool {
    matches!(c, '\u{2E80}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{FE30}'..='\u{FE4F}' | '\u{FF00}'..='\u{FFEF}')
}

/// `text` (English, as a panel shows it) in `lang`; itself if the table
/// has no translation of it. Text without a Latin letter, or that is
/// translated already, stays as it is.
pub fn tr_in(lang: Lang, text: &str) -> Cow<'_, str> {
    if lang == Lang::En || !text.bytes().any(|b| b.is_ascii_alphabetic()) || text.chars().any(is_cjk) {
        return Cow::Borrowed(text);
    }
    tr_at(lang, text, 0)
}

thread_local! {
    /// Texts translated on this thread, by English text: a panel measures
    /// and draws the same texts again and again.
    static DONE: RefCell<HashMap<String, Option<String>>> = RefCell::default();
    static VERBATIM: Cell<bool> = const { Cell::new(false) };
}

/// `text` in the language the panels are drawn in.
pub fn tr(text: &str) -> Cow<'_, str> {
    let lang = Lang::current();
    if lang == Lang::En || VERBATIM.get() {
        return Cow::Borrowed(text);
    }
    let done = DONE.with_borrow_mut(|done| {
        if let Some(hit) = done.get(text) {
            return hit.clone();
        }
        if done.len() >= 4096 {
            done.clear();
        }
        let made = match tr_in(lang, text) {
            Cow::Owned(made) => Some(made),
            Cow::Borrowed(_) => None,
        };
        done.insert(text.to_owned(), made.clone());
        made
    });
    done.map_or(Cow::Borrowed(text), Cow::Owned)
}

/// Runs `f` with text drawn as it is, untranslated: key caps name the keys
/// as the keyboard does.
pub fn verbatim<T>(f: impl FnOnce() -> T) -> T {
    let before = VERBATIM.replace(true);
    let out = f();
    VERBATIM.set(before);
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
    fn translated_text_and_text_without_words_stay_as_they_are() {
        assert_eq!(tr_in(Lang::ZhCn, "开启"), "开启");
        assert_eq!(tr_in(Lang::ZhCn, "61 / 12.5 ms"), "61 / 12.5 ms");
        let done = with_lang(Lang::ZhCn, || tr("on").into_owned());
        assert_eq!(done, "开启");
        assert_eq!(with_lang(Lang::ZhCn, || verbatim(|| tr("on").into_owned())), "on");
        assert_eq!(tr("on"), "on");
    }

    #[test]
    fn joining_templates_only_join_translated_texts() {
        assert_eq!(tr_in(Lang::ZhCn, "Upscaling mode: Balanced"), "超分辨率模式：平衡");
        assert_eq!(tr_in(Lang::ZhCn, "Upscaling mode: Balanced, from the next start"), "超分辨率模式：平衡，下次启动生效");
        // English the table lacks stays English, without Chinese punctuation.
        assert_eq!(tr_in(Lang::ZhCn, "No such text, nor this"), "No such text, nor this");
        assert_eq!(tr_in(Lang::ZhCn, "No such: text"), "No such: text");
    }

    #[test]
    fn a_sentence_is_found_without_its_full_stop() {
        // The F10 header adds a full stop to the limiter's tip.
        assert_eq!(tr_in(Lang::ZhCn, "Turn on upscaling."), "开启超分辨率。");
        assert_eq!(
            tr_in(Lang::ZhCn, "97% busy. Turn on frame generation or lower the upscaling mode."),
            "占用 97%。开启帧生成或降低超分辨率模式。"
        );
        assert_eq!(tr_in(Lang::ZhTw, "Turn on upscaling."), "開啟超解析度。");
    }
}
