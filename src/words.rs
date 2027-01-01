//! Everything Glide says. The texts are in ui/words, one "name text" line each.

use crate::settings::{LANGUAGE, get};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_RIGHT, MB_RTLREADING};

const ENGLISH: &str = include_str!("../ui/words/en.txt");

struct Language {
    /// The number Windows has for it.
    windows: u16,
    code: &'static str,
    right_to_left: bool,
    words: &'static str,
}

/// In the order of the setting. A new one also needs its name in the page and one more for the setting.
const LANGUAGES: [Language; 2] = [
    Language { windows: 0x09, code: "en", right_to_left: false, words: ENGLISH },
    Language { windows: 0x01, code: "ar", right_to_left: true, words: include_str!("../ui/words/ar.txt") },
];

fn lines(file: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    file.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once(' '))
}

fn find(file: &'static str, name: &str) -> Option<&'static str> {
    lines(file).find(|l| l.0 == name).map(|l| l.1)
}

/// What Windows speaks if Glide can, or else English.
pub fn windows_language() -> u32 {
    let windows = unsafe { GetUserDefaultUILanguage() } & 0x3FF; // without the country
    LANGUAGES.iter().position(|l| l.windows == windows).unwrap_or(0) as u32
}

/// The language Glide speaks.
fn language() -> &'static Language {
    &LANGUAGES[get(LANGUAGE) as usize]
}

/// Whether it is read from right to left.
pub fn right_to_left() -> bool {
    language().right_to_left
}

/// The same for a message box.
pub fn box_side() -> u32 {
    if right_to_left() { MB_RTLREADING | MB_RIGHT } else { 0 }
}

fn text(words: &'static str, name: &'static str) -> &'static str {
    find(words, name).or_else(|| find(ENGLISH, name)).unwrap_or(name)
}

/// The text with this name, in English when the language does not have it.
pub fn word(name: &'static str) -> &'static str {
    text(language().words, name)
}

/// The same for Windows.
pub fn wide(name: &'static str) -> Vec<u16> {
    word(name).encode_utf16().chain([0]).collect()
}

/// All of them for the page, as a script.
pub fn script() -> String {
    let all: String = lines(ENGLISH).map(|(name, _)| format!("{name}:{:?},", word(name))).collect();
    let (chosen, l) = (get(LANGUAGE), language());
    let way = if l.right_to_left { "rtl" } else { "ltr" };
    format!("var WORDS={{{all}}},LANGUAGE={chosen},CODE='{}',WAY='{way}'", l.code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_has_one_text() {
        let all: Vec<_> = lines(ENGLISH).collect();
        for (i, (name, text)) in all.iter().enumerate() {
            assert!(name.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "{name:?} is no name");
            assert!(!text.trim().is_empty() && !text.contains(['<', '&']), "{name} would upset the page");
            assert!(all[..i].iter().all(|a| a.0 != *name), "{name} is there twice");
        }
    }

    /// A name that is asked for needs a text, and a text that nobody asks for can go.
    #[test]
    fn the_names_in_use_are_the_names_in_the_file() {
        let page = include_str!("../ui/panel.html");
        let code = [include_str!("main.rs"), include_str!("sense.rs"), include_str!("panel.rs")].concat();
        let after = |source: &str, before: &str| -> Vec<String> {
            let starts = source.match_indices(before).filter(|(i, _)| !source.as_bytes()[i - 1].is_ascii_alphanumeric());
            starts.filter_map(|(i, _)| source[i + before.len()..].split(['"', '\'']).next()).map(String::from).collect()
        };
        let in_page = ["data-t=\"", "data-label=\"", "data-title=\"", "t('"].map(|b| after(page, b));
        let in_code = ["word(\"", "wide(\""].map(|b| after(&code, b));
        for name in in_page.iter().chain(&in_code).flatten() {
            assert!(find(ENGLISH, name).is_some(), "{name} has no text");
        }
        for (name, _) in lines(ENGLISH) {
            let used = ['"', '\''].iter().any(|q| [page, &code].iter().any(|s| s.contains(&format!("{q}{name}{q}"))));
            assert!(used, "nobody asks for {name}");
        }
    }

    /// What a language has is asked for, and keeps what Glide fills in.
    #[test]
    fn every_language_fits_the_english() {
        let braces = |text: &str| -> Vec<String> {
            let mut all: Vec<_> = text.split('{').skip(1).filter_map(|p| p.split('}').next()).map(String::from).collect();
            all.sort();
            all
        };
        for l in &LANGUAGES {
            let all: Vec<_> = lines(l.words).collect();
            for (i, (name, text)) in all.iter().enumerate() {
                let english = find(ENGLISH, name).unwrap_or_else(|| panic!("{}: nobody asks for {name}", l.code));
                assert_eq!(braces(text), braces(english), "{}: {name}", l.code);
                assert!(!text.trim().is_empty() && !text.contains(['<', '&']), "{}: {name} would upset the page", l.code);
                assert!(all[..i].iter().all(|a| a.0 != *name), "{}: {name} is there twice", l.code);
            }
        }
        assert_eq!(crate::settings::KEYS[LANGUAGE].3 as usize + 1, LANGUAGES.len());
    }

    /// Windows has only so much room for the texts of the icon near the clock, and one place of it is for the end.
    #[test]
    fn the_texts_near_the_clock_fit() {
        for l in &LANGUAGES {
            for (name, most) in [("tip", 127), ("news_title", 63), ("news_text", 255)] {
                let long = text(l.words, name).encode_utf16().count();
                assert!(long <= most, "{}: {name} has {long} of {most}", l.code);
            }
        }
    }

    #[test]
    fn a_missing_text_is_english() {
        assert_eq!(find("size Boyut\n# quit no\n", "quit"), None);
        assert_eq!(find("size Boyut", "size"), Some("Boyut"));
        assert_eq!(text("size Boyut", "size"), "Boyut");
        assert_eq!(text("size Boyut", "quit"), "Quit");
    }
}
