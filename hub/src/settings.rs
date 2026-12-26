//! What the person turned on or off, in `settings.json`.
use crate::agents::home;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::Mutex;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Show on screen what the person said.
    pub mine: bool,
    /// Show on screen what the agent says, as it says it.
    pub theirs: bool,
    /// Show the messages agents send to each other.
    pub between: bool,
    /// Show, on the face of the current conversation, the button that opens its chat.
    pub shortcut: bool,
    /// Listen all the time, for the name of an agent.
    pub wake: bool,
    /// Read answers aloud.
    pub aloud: bool,
    /// A code such as `pt` or `en`. Without it, the language of the system.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// What is held with the number of an agent, such as `Ctrl+Alt`. Without it, `Alt`, which is Option on a Mac.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keys: Option<String>,
    /// Names of the person's own, of products and people, that are heard as something else without a hint.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { mine: true, theirs: true, between: true, shortcut: true, wake: false, aloud: true, language: None, keys: None, words: Vec::new() }
    }
}

/// What is missing or wrong in the file is as it was at first, and the rest of it holds.
pub fn load() -> Settings {
    let Ok(raw) = std::fs::read_to_string(home().join("settings.json")) else { return Settings::default() };
    let (settings, wrong) = read(&raw);
    // It is read all the time, and one mistake is told once.
    static TOLD: Mutex<String> = Mutex::new(String::new());
    let mut told = TOLD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if *told != wrong {
        if !wrong.is_empty() {
            crate::log::write(&format!("settings.json: {wrong}"));
        }
        *told = wrong;
    }
    settings
}

fn object(raw: &str) -> serde_json::Result<Map<String, Value>> {
    serde_json::from_str(crate::agents::plain(raw))
}

/// The settings, and what is wrong with them.
fn read(raw: &str) -> (Settings, String) {
    let given = match object(raw) {
        Ok(given) => given,
        Err(error) => return (Settings::default(), error.to_string()),
    };
    let (mut good, mut wrong) = (Map::new(), Vec::new());
    for (name, value) in given {
        let alone = Value::Object(Map::from_iter([(name.clone(), value.clone())]));
        match serde_json::from_value::<Settings>(alone) {
            Ok(_) => _ = good.insert(name, value),
            Err(error) => wrong.push(format!("{name}: {error}")),
        }
    }
    (serde_json::from_value(Value::Object(good)).unwrap_or_default(), wrong.join(". "))
}

/// What the person wrote in the file and Clarim does not know stays there. A file that cannot be read at all, for a
/// comma too many, is kept beside the new one.
pub fn save(settings: &Settings) -> Result<()> {
    let path = home().join("settings.json");
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let mut all = object(&old).unwrap_or_default();
    if all.is_empty() && !old.trim().is_empty() && old.trim() != "{}" {
        std::fs::copy(&path, home().join("settings.old.json"))?;
    }
    if let Value::Object(new) = serde_json::to_value(settings)? {
        all.extend(new);
    }
    crate::agents::write(&path, &serde_json::to_string_pretty(&all)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_wrong_value_does_not_undo_the_others() {
        let (settings, wrong) =
            read("\u{feff}{\"wake\": \"yes\", \"aloud\": false, \"words\": [\"Yara\"], \"keys\": \"Ctrl+Alt\", \"mine\": null, \"new\": 1}");
        let expected = Settings { aloud: false, words: vec!["Yara".into()], keys: Some("Ctrl+Alt".into()), ..Settings::default() };
        assert_eq!(settings, expected);
        assert!(wrong.contains("wake: ") && wrong.contains("mine: ") && !wrong.contains("new"), "{wrong}");
        let (settings, wrong) = read("{\"aloud\": false,}");
        assert!(settings == Settings::default() && !wrong.is_empty());
        assert_eq!(read("{}"), (Settings::default(), String::new()));
    }
}
