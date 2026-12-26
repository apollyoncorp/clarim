//! JSON messages with an app that is already on this computer: over a child process (one JSON per line)
//! or over a local socket (one JSON per WebSocket message).
use crate::lang::Say;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{OwnedMutexGuard, mpsc};

/// Where people's programs usually are. An app opened from the Finder does not get the terminal's PATH.
fn usual() -> Vec<PathBuf> {
    let home = std::env::home_dir().unwrap_or_default();
    let mut folders: Vec<PathBuf> = ["/opt/homebrew/bin", "/usr/local/bin"].map(Into::into).into();
    folders.extend([".local/bin", ".npm-global/bin", ".bun/bin", ".volta/bin", "Library/pnpm", "AppData/Roaming/npm"].map(|folder| home.join(folder)));
    folders.extend(newest_node(&home.join(".nvm/versions/node")));
    folders
}

fn in_path() -> Vec<PathBuf> {
    std::env::var_os("PATH").iter().flat_map(std::env::split_paths).collect()
}

/// Where a program is.
pub fn find(program: &str) -> PathBuf {
    // On Windows, npm installs a script and not a program.
    let endings: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };
    let names = |folder: PathBuf| endings.iter().map(move |ending| folder.join(format!("{program}{ending}")));
    usual().into_iter().chain(in_path()).flat_map(names).find(|path| path.is_file()).unwrap_or_else(|| program.into())
}

/// A program of the person. What npm installs begins by looking for Node, so it needs the usual folders too.
pub fn app(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut command = quiet(program);
    if let Ok(path) = std::env::join_paths(in_path().into_iter().chain(usual())) {
        command.env("PATH", path);
    }
    command
}

/// Starts nothing yet. On Windows, a program made for the terminal would open a black window each time.
pub fn quiet(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut, reason = "only Windows changes it")]
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(NO_WINDOW);
    }
    command
}

/// nvm keeps one folder for each version of Node, with the programs that npm installed in it.
fn newest_node(versions: &std::path::Path) -> Option<PathBuf> {
    let number = |path: &PathBuf| -> Vec<u32> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.trim_start_matches('v').split('.').map(|part| part.parse().unwrap_or(0)).collect()
    };
    let folders = std::fs::read_dir(versions).ok()?.flatten().map(|entry| entry.path());
    Some(folders.max_by_key(number)?.join("bin"))
}

pub struct Rpc {
    child: Option<Child>,
    /// Dropped only when the program has ended.
    pub keeps: Option<OwnedMutexGuard<()>>,
    outgoing: mpsc::Sender<String>,
    incoming: mpsc::Receiver<Value>,
    next: u64,
    /// Notifications that arrived while a call was waiting for its reply.
    pending: Vec<Value>,
}

/// Its input closes, and it ends by itself. Killed at once, Codex leaves behind the programs it had opened, such as MCP servers.
impl Drop for Rpc {
    fn drop(&mut self) {
        if let (Some(mut child), Ok(runtime)) = (self.child.take(), tokio::runtime::Handle::try_current()) {
            let keeps = self.keeps.take();
            runtime.spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
                // The time is over, and it is killed before the next one takes its place.
                drop(child);
                drop(keeps);
            });
        }
    }
}

impl Rpc {
    pub fn spawn(program: &str, args: &[&str]) -> Result<Self> {
        let mut child = Command::from(app(find(program)))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| if error.kind() == std::io::ErrorKind::NotFound { Say::ProgramMissing.into() } else { anyhow!("starting {program}: {error}") })?;
        let mut input = child.stdin.take().expect("piped");
        let mut output = BufReader::new(child.stdout.take().expect("piped")).lines();
        let (outgoing, mut to_app) = mpsc::channel::<String>(16);
        let (from_app, incoming) = mpsc::channel(256);
        tokio::spawn(async move {
            while let Some(line) = to_app.recv().await {
                if input.write_all(format!("{line}\n").as_bytes()).await.is_err() || input.flush().await.is_err() {
                    break;
                }
            }
        });
        tokio::spawn(async move {
            while let Ok(Some(line)) = output.next_line().await {
                let Ok(value) = serde_json::from_str(&line) else { continue };
                if from_app.send(value).await.is_err() {
                    break;
                }
            }
        });
        Ok(Self { child: Some(child), keeps: None, outgoing, incoming, next: 0, pending: Vec::new() })
    }

    /// The first thing said to a program. One that is broken closes, or takes it and says nothing.
    pub async fn greet(&mut self, about: Value) -> Result<()> {
        let hello = tokio::time::timeout(Duration::from_secs(30), self.call("initialize", about)).await;
        if !matches!(hello, Ok(Ok(_))) {
            bail!(Say::ProgramBroken);
        }
        self.notify("initialized").await
    }

    #[cfg(unix)]
    pub async fn socket(path: &std::path::Path) -> Result<Self> {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let stream = tokio::net::UnixStream::connect(path).await?;
        let (socket, _) = tokio_tungstenite::client_async("ws://localhost/", stream).await?;
        let (mut sink, mut source) = socket.split();
        let (outgoing, mut to_app) = mpsc::channel::<String>(16);
        let (from_app, incoming) = mpsc::channel(256);
        tokio::spawn(async move {
            while let Some(text) = to_app.recv().await {
                if sink.send(Message::text(text)).await.is_err() {
                    break;
                }
            }
            // Without this, the app keeps the connection, and goes on telling it about the conversation.
            let _ = sink.close().await;
        });
        tokio::spawn(async move {
            while let Some(Ok(message)) = source.next().await {
                let Some(value) = message.to_text().ok().and_then(|text| serde_json::from_str(text).ok()) else { continue };
                if from_app.send(value).await.is_err() {
                    break;
                }
            }
        });
        Ok(Self { child: None, keeps: None, outgoing, incoming, next: 0, pending: Vec::new() })
    }

    async fn write(&mut self, message: Value) -> Result<()> {
        self.outgoing.send(message.to_string()).await.context("the app closed the connection")
    }

    async fn read(&mut self) -> Result<Value> {
        self.incoming.recv().await.context("the app closed the connection")
    }

    pub async fn notify(&mut self, method: &str) -> Result<()> {
        self.write(json!({"jsonrpc": "2.0", "method": method, "params": {}})).await
    }

    /// Answers something the app asked.
    pub async fn reply(&mut self, id: &Value, result: Value) -> Result<()> {
        self.write(json!({"jsonrpc": "2.0", "id": id, "result": result})).await
    }

    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next += 1;
        let id = self.next;
        self.write(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).await?;
        loop {
            let message = self.read().await?;
            if message["method"].is_null() && message["id"] == id {
                if let Some(error) = message.get("error") {
                    bail!("{method}: {}", error["message"].as_str().unwrap_or("refused"));
                }
                return Ok(message["result"].clone());
            }
            self.pending.push(message);
        }
    }

    /// The next notification, those held back during a call first.
    pub async fn event(&mut self) -> Result<Value> {
        if self.pending.is_empty() { self.read().await } else { Ok(self.pending.remove(0)) }
    }
}

/// An app that is not there, for the tests: every call gets `result`, and after `begins` it tells the `story`. Gives what it heard.
#[cfg(all(test, unix))]
pub async fn pretend(name: &str, result: Value, begins: &'static str, story: Vec<Value>) -> (Rpc, tokio::task::JoinHandle<Vec<Value>>) {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let path = std::env::temp_dir().join(format!("clarim-{name}-{}.sock", std::process::id()));
    let door = tokio::net::UnixListener::bind(&path).unwrap();
    let app = tokio::spawn(async move {
        let mut socket = tokio_tungstenite::accept_async(door.accept().await.unwrap().0).await.unwrap();
        let mut heard = Vec::new();
        while let Some(Ok(message)) = socket.next().await {
            let Ok(asked) = serde_json::from_str::<Value>(message.to_text().unwrap_or_default()) else { break };
            let mut say = Vec::new();
            if asked["method"].is_string() && !asked["id"].is_null() {
                say.push(json!({"id": asked["id"], "result": result}));
            }
            if asked["method"] == begins {
                say.extend(story.iter().cloned());
            }
            heard.push(asked);
            for line in say {
                if socket.send(Message::text(line.to_string())).await.is_err() {
                    return heard;
                }
            }
        }
        heard
    });
    let rpc = Rpc::socket(&path).await.unwrap();
    std::fs::remove_file(path).unwrap();
    (rpc, app)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Opened from the Finder, only the folders of the system are in PATH, and a program that npm installed looks for Node.
    #[test]
    fn a_program_gets_the_usual_folders() {
        let mut command = app("true");
        let path = command.get_envs().find(|(name, _)| *name == "PATH").and_then(|(_, value)| value).unwrap().to_owned();
        let folders: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert!(folders.contains(&"/opt/homebrew/bin".into()) && folders.contains(&"/usr/local/bin".into()));
        // What the person has comes first.
        assert!(folders.starts_with(&in_path()));
        assert!(command.status().unwrap().success());
    }

    #[tokio::test]
    async fn a_program_that_does_not_open_is_told() {
        assert_eq!(Rpc::spawn("clarim-no-such-program", &[]).err().unwrap().downcast_ref(), Some(&Say::ProgramMissing));
        let mut closes = Rpc::spawn("true", &[]).unwrap();
        assert_eq!(closes.greet(json!({})).await.unwrap_err().downcast_ref(), Some(&Say::ProgramBroken));
    }
}
