use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::hotkey::Hotkey;
use crate::{Result, platform};

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub excluded_apps: Vec<String>,
    pub ignored_words: Vec<String>,
    /// Suggest fixes when typing pauses.
    pub review_on_pause: bool,
    pub fix_hotkey: Hotkey,
    /// Read the whole text on a pause, for grammar and punctuation.
    pub check_grammar: bool,
    /// A larger model that improves on the built-in one, by its name in Ollama.
    pub ollama_model: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            excluded_apps: platform::DEFAULT_EXCLUDED_APPS.iter().map(ToString::to_string).collect(),
            ignored_words: Vec::new(),
            review_on_pause: true,
            fix_hotkey: Hotkey::default(),
            check_grammar: true,
            ollama_model: None,
        }
    }
}

impl Settings {
    pub fn is_excluded(&self, app: &str) -> bool {
        contains(&self.excluded_apps, app)
    }

    pub fn set_excluded(&mut self, app: &str, is_excluded: bool) {
        self.excluded_apps.retain(|name| !same(name, app));
        if is_excluded {
            self.excluded_apps.push(app.to_owned());
        }
    }

    pub fn ignore_word(&mut self, word: &str) {
        if !contains(&self.ignored_words, word) {
            self.ignored_words.push(word.to_owned());
        }
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn contains(list: &[String], entry: &str) -> bool {
    list.iter().any(|listed| same(listed, entry))
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Json {
    #[serde(default)]
    excluded_apps: Option<Vec<Option<String>>>,
    #[serde(default)]
    ignored_words: Option<Vec<Option<String>>>,
    #[serde(default)]
    review_on_pause: Option<bool>,
    #[serde(default)]
    fix_hotkey: Option<String>,
    #[serde(default)]
    check_grammar: Option<bool>,
    #[serde(default)]
    ollama_model: Option<String>,
}

/// Reads and writes settings.json. Holds no state, so edits made by hand are never lost.
pub struct SettingsFile {
    path: PathBuf,
}

/// Changes whenever the file does.
pub type Stamp = Option<(SystemTime, u64)>;

impl SettingsFile {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn stamp(&self) -> Stamp {
        let data = std::fs::metadata(&self.path).ok()?;
        Some((data.modified().ok()?, data.len()))
    }

    /// Fails if the file exists but cannot be understood.
    pub fn load(&self) -> Result<Settings> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Settings::default()),
            Err(error) => return Err(error.into()),
        };
        let json: Json = serde_json::from_str(&plain_json(&text))?;
        let default = Settings::default();
        Ok(Settings {
            excluded_apps: json
                .excluded_apps
                .map_or(default.excluded_apps, |names| clean(names).map(without_exe).collect()),
            ignored_words: clean(json.ignored_words.unwrap_or_default()).collect(),
            review_on_pause: json.review_on_pause.unwrap_or(default.review_on_pause),
            fix_hotkey: match json.fix_hotkey {
                Some(text) => text.parse().map_err(|()| format!("\"{text}\" cannot be used as fixHotkey."))?,
                None => default.fix_hotkey,
            },
            check_grammar: json.check_grammar.unwrap_or(default.check_grammar),
            ollama_model: json.ollama_model.filter(|name| !name.trim().is_empty()),
        })
    }

    /// Applies a change to what is on disk now. An unreadable file is copied aside first, and the path of the
    /// copy is returned with the saved settings.
    pub fn update(&self, change: impl FnOnce(&mut Settings)) -> Result<(Settings, Option<PathBuf>)> {
        let mut backup = None;
        let mut settings = match self.load() {
            Ok(settings) => settings,
            Err(_) => {
                let seconds = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
                let copy = self.path.with_extension(format!("unreadable-{seconds}.json"));
                std::fs::copy(&self.path, &copy)?;
                backup = Some(copy);
                Settings::default()
            }
        };
        change(&mut settings);

        let json = Json {
            excluded_apps: Some(settings.excluded_apps.iter().cloned().map(Some).collect()),
            ignored_words: Some(settings.ignored_words.iter().cloned().map(Some).collect()),
            review_on_pause: Some(settings.review_on_pause),
            fix_hotkey: Some(settings.fix_hotkey.to_string()),
            check_grammar: Some(settings.check_grammar),
            ollama_model: settings.ollama_model.clone(),
        };
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let temporary = self.path.with_extension("json.tmp");
        std::fs::write(&temporary, serde_json::to_string_pretty(&json)?)?;
        std::fs::rename(&temporary, &self.path)?;
        Ok((settings, backup))
    }
}

fn clean(entries: Vec<Option<String>>) -> impl Iterator<Item = String> {
    entries.into_iter().flatten().map(|entry| entry.trim().to_owned()).filter(|entry| !entry.is_empty())
}

fn without_exe(name: String) -> String {
    let stem_length = name.len().saturating_sub(4);
    match name.get(stem_length..) {
        Some(end) if end.eq_ignore_ascii_case(".exe") => name[..stem_length].to_owned(),
        _ => name,
    }
}

/// Removes what people add when they edit by hand: comments, commas after the last entry, and the byte order
/// mark that Notepad can write.
fn plain_json(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text.trim_start_matches('\u{FEFF}');
    while let Some(character) = rest.chars().next() {
        let length = if character == '"' {
            let length = string_length(rest);
            plain.push_str(&rest[..length]);
            length
        } else if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/").map_or(rest.len(), |end| end + 2)
        } else {
            if matches!(character, ']' | '}') {
                let kept = plain.trim_end();
                if kept.ends_with(',') {
                    plain.truncate(kept.len() - 1);
                }
            }
            plain.push(character);
            character.len_utf8()
        };
        rest = &rest[length..];
    }
    plain
}

/// The length of the string literal that `text` starts with, including its quotes.
fn string_length(text: &str) -> usize {
    let mut is_escaped = false;
    for (index, character) in text.char_indices().skip(1) {
        match character {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => return index + 1,
            _ => {}
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A settings file in a new folder that is deleted afterwards.
    struct Scratch(SettingsFile);

    impl Scratch {
        fn new(name: &str) -> Self {
            let folder = format!("corrector-test-{}-{name}", std::process::id());
            Self(SettingsFile::new(std::env::temp_dir().join(folder).join("settings.json")))
        }

        fn with(name: &str, text: &str) -> Self {
            let scratch = Self::new(name);
            std::fs::create_dir_all(scratch.0.path().parent().unwrap()).unwrap();
            std::fs::write(scratch.0.path(), text).unwrap();
            scratch
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.path().parent().unwrap());
        }
    }

    #[test]
    fn missing_file_means_defaults_and_is_not_created() {
        let Scratch(file) = &Scratch::new("missing");
        assert_eq!(file.load().unwrap(), Settings::default());
        assert!(!file.path().exists());
    }

    #[test]
    fn reads_a_file_from_the_first_version() {
        let text = r#"{
  "excludedApps": ["WindowsTerminal", "Code"],
  "ignoredWords": ["don't"]
}"#;
        let settings = Scratch::with("first", text).0.load().unwrap();
        assert_eq!(settings.excluded_apps, ["WindowsTerminal", "Code"]);
        assert_eq!(settings.ignored_words, ["don't"]);
        assert!(settings.review_on_pause);
    }

    #[test]
    fn reads_a_file_edited_by_hand() {
        let text = "\u{FEFF}{ // note\n /* , ] */ \"excludedApps\": [\"Foo.exe\", null, \" \", \"a,]//b\\\"\", ],\n \"reviewOnPause\": false, }";
        let settings = Scratch::with("hand", text).0.load().unwrap();
        assert_eq!(settings.excluded_apps, ["Foo", "a,]//b\""]);
        assert!(!settings.review_on_pause);
    }

    #[test]
    fn saves_changes() {
        let Scratch(file) = &Scratch::new("saves");
        file.update(|settings| {
            settings.set_excluded("Slack", true);
            settings.set_excluded("CODE", false);
            settings.ignore_word("caf\u{E9}");
            settings.ignore_word("Caf\u{E9}");
            settings.review_on_pause = false;
            settings.ollama_model = Some("gemma4:e2b".into());
            settings.fix_hotkey = "F8".parse().unwrap();
        })
        .unwrap();

        let settings = file.load().unwrap();
        assert!(settings.is_excluded("slack") && !settings.is_excluded("Code"));
        assert_eq!(settings.ignored_words, ["caf\u{E9}"]);
        assert!(!settings.review_on_pause);
        assert_eq!(settings.fix_hotkey.to_string(), "F8");
        assert_eq!(settings.ollama_model.as_deref(), Some("gemma4:e2b"));
    }

    #[test]
    fn a_hotkey_that_types_text_is_a_mistake() {
        assert!(Scratch::with("hotkey", r#"{"fixHotkey": "a"}"#).0.load().is_err());
    }

    #[test]
    fn keeps_a_copy_of_a_broken_file() {
        let Scratch(file) = &Scratch::with("broken", "{ broken");
        assert!(file.load().is_err());
        let (_, backup) = file.update(|settings| settings.ignore_word("x")).unwrap();
        assert_eq!(std::fs::read_to_string(backup.unwrap()).unwrap(), "{ broken");
        assert_eq!(file.load().unwrap().ignored_words, ["x"]);
    }
}
