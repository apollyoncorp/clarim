use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum App {
    Claude,
    Codex,
    Muse,
    Orca,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Voice {
    /// A Microsoft voice, such as `pt-BR-AntonioNeural`, or one of this computer: `local-M1` to `local-F5`,
    /// or Kokoro's, alone or mixed, such as `kokoro-pf_dora+af_heart`.
    pub name: String,
    /// Faster or slower, in percent.
    #[serde(default)]
    pub rate: i32,
    /// Only for the Microsoft voices.
    #[serde(default)]
    pub pitch: i32,
    /// Metallic effect: 0 is clean, 1 is the full effect.
    #[serde(default)]
    pub metal: f32,
    /// The voice of this computer to use when the service fails, `M1` to `F5`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spare: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub app: App,
    /// The chat this agent lives in: the session or thread id of its app.
    pub session: String,
    /// Only in Orca: the paired computer the agent is on, by its name there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Other names it answers to when called by voice, or whole phrases.
    #[serde(default)]
    pub calls: Vec<String>,
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub voice: Voice,
}

impl Agent {
    /// By its id or its name, in capital letters or not.
    pub fn is(&self, key: &str) -> bool {
        [&self.id, &self.name].into_iter().any(|name| name.to_lowercase() == key.to_lowercase())
    }

    /// The address that opens this chat in the Claude desktop app, when the chat is open there.
    pub fn link(&self) -> Option<String> {
        if self.app != App::Claude {
            return None;
        }
        let sessions = std::fs::read_dir(claude_home().join("sessions")).ok()?;
        let hosts = sessions.flatten().filter_map(|file| {
            let session: serde_json::Value = serde_json::from_slice(&std::fs::read(file.path()).ok()?).ok()?;
            (session["sessionId"] == self.session.as_str()).then(|| session["hostSessionId"].as_str().map(str::to_owned))?
        });
        let safe = |host: &String| host.starts_with("local_") && host.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c));
        hosts.into_iter().find(safe).map(|host| format!("claude://claude.ai/epitaxy/{host}"))
    }
}

/// `CLARIM_HOME`, or `~/.clarim`.
pub fn home() -> PathBuf {
    folder("CLARIM_HOME", ".clarim")
}

/// `CLAUDE_CONFIG_DIR`, or `~/.claude`.
pub fn claude_home() -> PathBuf {
    folder("CLAUDE_CONFIG_DIR", ".claude")
}

fn folder(variable: &str, usual: &str) -> PathBuf {
    std::env::var_os(variable).map(PathBuf::from).unwrap_or_else(|| {
        let user = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default();
        Path::new(&user).join(usual)
    })
}

/// The list as it is, or what is wrong with it. Before the first agent there is no list yet.
pub fn strict() -> Result<Vec<Agent>> {
    let path = home().join("agents.json");
    let raw = match std::fs::read_to_string(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        raw => raw.with_context(|| format!("reading {}", path.display()))?,
    };
    serde_json::from_str(plain(&raw)).with_context(|| format!("parsing {}", path.display()))
}

/// The list to work with. People change this file by hand while Clarim is open: an agent with a mistake is left out until
/// it is fixed, and while nothing can be read, everyone stays as they were.
pub fn load() -> Result<Vec<Agent>> {
    static LAST: Mutex<Option<(PathBuf, Vec<Agent>)>> = Mutex::new(None);
    static TOLD: Mutex<String> = Mutex::new(String::new());
    let path = home().join("agents.json");
    let read = match std::fs::read_to_string(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(error) => Err(error.into()),
        Ok(raw) => each(&raw).map_err(anyhow::Error::from),
    };
    let wrong = read.as_ref().map_or_else(|error| format!("{error:#}"), |(_, wrong)| wrong.clone());
    // It is read all the time, and one mistake is told once.
    let mut told = TOLD.lock().unwrap_or_else(PoisonError::into_inner);
    if *told != wrong {
        if !wrong.is_empty() {
            crate::log::write(&format!("agents.json: {wrong}"));
        }
        *told = wrong;
    }
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    match (read, &*last) {
        (Ok((list, _)), _) => {
            *last = Some((path, list.clone()));
            Ok(list)
        }
        (Err(_), Some((same, list))) if *same == path => Ok(list.clone()),
        (Err(error), _) => Err(error.context(format!("parsing {}", path.display()))),
    }
}

/// The agents that can be read, and what is wrong with the others.
fn each(raw: &str) -> serde_json::Result<(Vec<Agent>, String)> {
    let (mut list, mut wrong): (Vec<Agent>, _) = (Vec::new(), Vec::new());
    for (index, one) in serde_json::from_str::<Vec<serde_json::Value>>(plain(raw))?.into_iter().enumerate() {
        match serde_json::from_value::<Agent>(one) {
            Ok(agent) if list.iter().any(|other| other.id == agent.id) => wrong.push(format!("agent {}: another one has the id {}", index + 1, agent.id)),
            Ok(agent) => list.push(agent),
            Err(error) => wrong.push(format!("agent {}: {error}", index + 1)),
        }
    }
    Ok((list, wrong.join(". ")))
}

/// Some editors put an invisible mark at the beginning.
pub(crate) fn plain(raw: &str) -> &str {
    raw.trim_start_matches('\u{feff}')
}

/// In the order they are given to new agents, so that who speaks can be told by ear and by eye.
const VOICES: [&str; 10] = ["M1", "F1", "M2", "F2", "M3", "F3", "M4", "F5", "M5", "F4"];
const COLORS: [&str; 8] = ["#c3ccd4", "#e2a336", "#6fb1ff", "#7fcf8f", "#d98be0", "#ff8f7a", "#5fd0c8", "#c9b6ff"];

/// The one that the fewest agents have.
fn free<'a>(options: &[&'a str], used: impl Fn(&str) -> usize) -> &'a str {
    options.iter().min_by_key(|option| used(option)).expect("there is one")
}

/// Puts a new agent at the end of the list, or changes the one with the same id. Without an id, one is made from its name,
/// and without a voice or a color it gets one that nobody has.
pub fn keep(mut agent: Agent) -> Result<Agent> {
    agent.name = agent.name.split_whitespace().collect::<Vec<_>>().join(" ");
    ensure!(!agent.name.is_empty() && agent.name.chars().count() <= 40, "a name has from 1 to 40 letters");
    ensure!(!agent.session.is_empty(), "the agent needs a chat");
    let _alone = alone()?;
    let path = home().join("agents.json");
    // A list that cannot be read is not replaced by a new one.
    let mut all = strict()?;
    let same = |a: &Agent, b: &Agent| a.name.to_lowercase() == b.name.to_lowercase() || (a.app == b.app && a.session == b.session && a.host == b.host);
    if let Some(other) = all.iter().find(|other| other.id != agent.id && same(other, &agent)) {
        bail!("{} already has this name or this chat", other.name);
    }
    if agent.id.is_empty() {
        let plain: String = agent.name.nfd().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase();
        let base = if plain.is_empty() { "agent" } else { &plain };
        let free = |id: &String| all.iter().all(|other| other.id != *id);
        agent.id = std::iter::once(base.to_owned()).chain((2..).map(|n| format!("{base}{n}"))).find(free).expect("numbers do not end");
    }
    match all.iter_mut().find(|other| other.id == agent.id) {
        Some(old) => *old = agent.clone(),
        None => {
            if agent.voice.name.is_empty() {
                let voice = free(&VOICES, |voice| all.iter().filter(|other| other.voice.name.strip_prefix("local-") == Some(voice)).count());
                agent.voice.name = format!("local-{voice}");
            }
            if agent.color.is_empty() {
                agent.color = free(&COLORS, |color| all.iter().filter(|other| other.color.eq_ignore_ascii_case(color)).count()).into();
            }
            all.push(agent.clone());
        }
    }
    write(&path, &serde_json::to_string_pretty(&all)?)?;
    Ok(agent)
}

/// Two terminals that open together both change the list. Until this is dropped, the other one waits.
fn alone() -> Result<std::fs::File> {
    std::fs::create_dir_all(home())?;
    let file = std::fs::File::create(home().join("agents.lock"))?;
    file.lock()?;
    Ok(file)
}

/// Takes the agent off the list. Its chat is not touched.
pub fn remove(key: &str) -> Result<()> {
    let _alone = alone()?;
    let list = strict()?;
    let id = list.iter().find(|agent| agent.is(key)).map(|agent| agent.id.clone()).with_context(|| format!("there is no agent called {key}"))?;
    let left: Vec<Agent> = list.into_iter().filter(|agent| agent.id != id).collect();
    write(&home().join("agents.json"), &serde_json::to_string_pretty(&left)?)
}

/// Replaces a file that only this user can read. Whoever reads it at the same time sees the old one or the new one,
/// never half of it.
pub fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let new = path.with_extension(format!("{}.new", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = || -> std::io::Result<()> {
        let mut file = options.open(&new)?;
        std::io::Write::write_all(&mut file, text.as_bytes())?;
        // Else a power cut can leave the new name on an empty file.
        file.sync_all()?;
        std::fs::rename(&new, path)
    };
    // With the disk full, for example.
    Ok(written().inspect_err(|_| drop(std::fs::remove_file(&new)))?)
}
