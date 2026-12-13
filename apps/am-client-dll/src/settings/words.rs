//! Our texts in the game's languages: one JSON file per language,
//! `languages/<code>.json`, built in (our own translations).
//!
//! A file is an object of texts by key (`"voice.tab": "Voice"`), with
//! `"codes"`: the language codes the title may name it by (`["pl",
//! "pl-pl"]`). A text a language lacks is the English one.
//!
//! Players and servers add languages, or change our texts, without a new
//! build: `<AMERICANM_HOME>/languages/<code>.json` (same keys) is read over
//! the built-in file for its codes, or is a language of its own.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// The built-in files.
const BUILT_IN: [&str; 12] = [
    include_str!("../../languages/en.json"),
    include_str!("../../languages/pl.json"),
    include_str!("../../languages/de.json"),
    include_str!("../../languages/fr.json"),
    include_str!("../../languages/it.json"),
    include_str!("../../languages/es.json"),
    include_str!("../../languages/pt.json"),
    include_str!("../../languages/ru.json"),
    include_str!("../../languages/ja.json"),
    include_str!("../../languages/ko.json"),
    include_str!("../../languages/zh-hans.json"),
    include_str!("../../languages/zh-hant.json"),
];

/// One language's texts.
struct Language {
    /// Lower case.
    codes: Vec<String>,
    texts: HashMap<String, String>,
}

/// A file's language: its texts and codes (with `code`, the file's name,
/// when it has one). None when it is not a JSON object.
fn parse(json: &str, code: Option<&str>) -> Option<Language> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let o = v.as_object()?;
    let mut codes: Vec<String> = o
        .get("codes")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
        .filter_map(|c| c.as_str())
        .chain(code)
        .map(str::to_ascii_lowercase)
        .collect();
    codes.dedup();
    let texts = o
        .iter()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
        .collect();
    Some(Language { codes, texts })
}

/// The built-in languages, then the player's files over them.
fn languages(home: Option<&std::path::Path>) -> Vec<Language> {
    let mut all: Vec<Language> = BUILT_IN.iter().filter_map(|j| parse(j, None)).collect();
    let files = home
        .and_then(|h| std::fs::read_dir(h.join("languages")).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        });
    for path in files {
        let code = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned);
        let Some(lang) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|j| parse(&j, code.as_deref()))
        else {
            continue;
        };
        match all
            .iter_mut()
            .find(|l| l.codes.iter().any(|c| lang.codes.contains(c)))
        {
            Some(l) => l.texts.extend(lang.texts),
            None => all.push(lang),
        }
    }
    all
}

/// The texts in one language, English where it has none.
pub struct Words {
    texts: HashMap<String, String>,
}

impl Words {
    /// The text for `key` (the key itself when no language has it).
    pub fn get<'a>(&'a self, key: &'a str) -> &'a str {
        self.texts.get(key).map_or(key, String::as_str)
    }

    /// The words for the title's language `id` (the joaat of its code).
    fn build(all: &[Language], id: u32) -> Words {
        let has = |l: &&Language, f: &dyn Fn(&str) -> bool| l.codes.iter().any(|c| f(c));
        let mut texts = all
            .iter()
            .find(|l| has(l, &|c| c == "en"))
            .map(|l| l.texts.clone())
            .unwrap_or_default();
        if let Some(l) = all
            .iter()
            .find(|l| has(l, &|c| am_protocol::joaat(c) == id))
        {
            texts.extend(l.texts.clone());
        }
        Words { texts }
    }
}

static CACHE: Mutex<Vec<(u32, Arc<Words>)>> = Mutex::new(Vec::new());

/// The words for the title's language `id` (the joaat of its code, 0 while
/// unknown): read once per language.
pub fn for_language(id: u32) -> Arc<Words> {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, w)) = cache.iter().find(|(i, _)| *i == id) {
        return w.clone();
    }
    let home = std::env::var_os("AMERICANM_HOME").map(std::path::PathBuf::from);
    let w = Arc::new(Words::build(&languages(home.as_deref()), id));
    cache.push((id, w.clone()));
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    fn built_in() -> Vec<Language> {
        languages(None)
    }

    #[test]
    fn every_file_parses_and_has_its_codes() {
        let all = built_in();
        assert_eq!(all.len(), BUILT_IN.len());
        for l in &all {
            assert!(!l.codes.is_empty());
            assert!(
                l.texts.values().all(|t| !t.trim().is_empty()),
                "{:?}",
                l.codes
            );
        }
    }

    #[test]
    fn every_language_has_every_voice_text_and_no_strange_keys() {
        let all = built_in();
        let en = &all.iter().find(|l| l.codes.contains(&"en".into())).unwrap();
        for l in &all {
            for k in en.texts.keys().filter(|k| k.starts_with("voice.")) {
                assert!(l.texts.contains_key(k), "{:?} lacks {k}", l.codes);
            }
            for k in en.texts.keys().filter(|k| k.starts_with("tabs.")) {
                assert!(l.texts.contains_key(k), "{:?} lacks {k}", l.codes);
            }
            for k in l.texts.keys() {
                assert!(en.texts.contains_key(k), "{:?}: unknown {k}", l.codes);
            }
            // A row's label fits beside its value.
            for k in [
                "mode",
                "level",
                "volume",
                "mic_volume",
                "input",
                "output",
                "meter",
            ] {
                let label = &l.texts[&format!("voice.{k}")];
                assert!(label.chars().count() <= 30, "{:?}: {label}", l.codes);
            }
        }
    }

    #[test]
    fn the_titles_codes_pick_the_language_and_english_fills_in() {
        let all = built_in();
        let w = |code: &str| Words::build(&all, am_protocol::joaat(code));
        assert_eq!(w("pl").get("voice.tab"), "Głos");
        assert_eq!(w("pl-pl").get("binds.tab"), "Klawiszologia");
        assert_eq!(w("es-mx").get("voice.tab"), "Voz");
        assert_eq!(w("zh-tw").get("voice.tab"), "語音");
        assert_eq!(w("xx").get("voice.tab"), "Voice");
        assert_eq!(Words::build(&all, 0).get("voice.tab"), "Voice");
        assert_eq!(w("pl").get("no.such"), "no.such");
    }

    #[test]
    fn a_players_file_changes_texts_or_adds_a_language() {
        let dir = std::env::temp_dir().join(format!("am-words-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("languages")).unwrap();
        std::fs::write(dir.join("languages/pl.json"), r#"{"voice.tab": "Gadanie"}"#).unwrap();
        std::fs::write(
            dir.join("languages/cs.json"),
            r#"{"binds.tab": "Ovládání"}"#,
        )
        .unwrap();
        let all = languages(Some(&dir));
        let w = |code: &str| Words::build(&all, am_protocol::joaat(code));
        assert_eq!(w("pl-pl").get("voice.tab"), "Gadanie");
        assert_eq!(w("pl").get("voice.chat"), "Czat głosowy");
        assert_eq!(w("cs").get("binds.tab"), "Ovládání");
        assert_eq!(w("cs").get("voice.tab"), "Voice");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
