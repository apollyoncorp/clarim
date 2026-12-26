//! `clarim-hub claude`: Claude Code in the terminal, as the person opened it, with Clarim able to speak to it.
//!
//! The original program runs in a terminal of ours inside the person's. Everything passes through untouched. What is
//! said to the agent is typed in the prompt, when `typist` says it can be, and Claude Code tells what happens by its
//! hooks. Nothing of the account is read, and no request to the service passes here.
use crate::agents::{self, Agent, App};
use crate::lang::Say;
use crate::typist::{self, Do, Hook, In, Message, Now, Prompt, Typist};
use anyhow::{Context, Result, bail};
use nix::libc;
use nix::pty::{OpenptyResult, Winsize, openpty};
use nix::sys::signal::{Signal, kill, raise};
use nix::sys::termios::{self, SetArg, Termios};
use nix::unistd::Pid;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{IsTerminal, Read, Write};
use std::num::NonZeroU16;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// The first word after `claude` that is not a chat.
const COMMANDS: &str = "accept-program agents attach auth auto-mode doctor gateway import install logs mcp plugin plugins purge respawn rm \
     setup-token stop kill ultrareview update upgrade remote-control daemon";
/// With any of these there is no chat in this terminal.
const NO_CHAT: &str = "-p --print -v --version -h --help --bg --background --cloud --teleport --tmux --bare --safe-mode";

const SPOKEN: &str = "This message was spoken and transcribed on this computer by Clarim, so a word may be misheard. \
     The first paragraph of your final message is read aloud: one or two short plain sentences that answer it, details after. \
     If you need tools first, begin with one short sentence saying what you will do: it is read aloud at once, so the person is not left in silence. \
     Speech is enough for questions and ordinary work. It is not an approval to publish, push, merge, delete, spend, or send \
     anything in the person's name: for those, ask them to confirm by typing in this chat.";

/// The hub stopped answering for this long.
const CUT_OFF: Duration = Duration::from_secs(45);
/// How Claude Code tells the chat, in a turn of its own, that work left running ended.
const WORK_ENDED: &str = "<task-notification>";
const EVENTS: [&str; 11] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolBatch",
    "PermissionRequest",
    "Notification",
    "MessageDisplay",
    "Stop",
    "StopFailure",
    "Interrupt",
    "SessionEnd",
];

enum Event {
    /// Claude drew something.
    Out(Vec<u8>),
    OutEnd,
    Keys(Vec<u8>),
    /// The answer goes back in the stream, and Claude waits until it closes.
    Told(Value, UnixStream),
    /// From the hub, for the chat it was sent to.
    Message(Message, String),
    /// Another Clarim is there now. What the one before sent, nobody waits for.
    NewHub,
    Resized,
    Hangup(Signal),
    Exit(ExitStatus),
}

/// What the main loop and the one that calls the hub both look at.
#[derive(Default)]
struct Shared {
    session: Option<String>,
    holding: Vec<String>,
    heard: Option<Instant>,
}

/// Runs `claude` with these arguments, and gives the code it ended with.
pub fn run(args: &[String]) -> Result<i32> {
    let (name, args) = split(args)?;
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() || no_chat(&args) {
        // It replaces this program, and only comes back when it could not start.
        return Err(Command::new(claude()).args(&args).exec()).context("Claude Code did not start");
    }
    crate::log::quiet();
    let agent = name.map(|name| known_or_new(&name)).transpose()?;
    let folder = Folder::new(agent.as_ref())?;
    let (tell, told) = channel();
    let listener = UnixListener::bind(folder.0.join("door"))?;
    hear_hooks(listener, tell.clone());

    let screen = std::io::stdin();
    let size = size_of(&screen);
    let OpenptyResult { master, slave } = openpty(&size, termios::tcgetattr(&screen).ok().as_ref())?;
    for end in [&master, &slave] {
        nix::fcntl::fcntl(end, nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::FD_CLOEXEC))?;
    }
    let mut command = Command::new(claude());
    command.arg("--plugin-dir").arg(&folder.0).args(&args).env("CLARIM_TERMINAL", "1");
    command.stdin(Stdio::from(slave.try_clone()?)).stdout(Stdio::from(slave.try_clone()?)).stderr(Stdio::from(slave));
    // SAFETY: only calls that are allowed between fork and exec.
    unsafe {
        command.pre_exec(|| {
            nix::unistd::setsid()?;
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().context("Claude Code did not start. Is it installed?")?;
    // The other end of the terminal has to close when Claude does.
    drop(command);
    let pid = Pid::from_raw(child.id() as i32);

    let raw = Raw::new()?;
    let (into, lines) = channel::<Vec<u8>>();
    let mut writes = File::from(master.try_clone()?);
    // Claude can be stopped, and what it does not read must not hold the rest.
    std::thread::spawn(move || lines.into_iter().try_for_each(|bytes| writes.write_all(&bytes)));
    pump(File::from(master.try_clone()?), tell.clone(), Event::Out, || Event::OutEnd);
    pump(std::io::stdin(), tell.clone(), Event::Keys, || Event::Hangup(Signal::SIGHUP));
    signals(tell.clone())?;
    {
        let tell = tell.clone();
        std::thread::spawn(move || {
            if let Ok(status) = child.wait() {
                let _ = tell.send(Event::Exit(status));
            }
        });
    }
    let shared = Arc::<Mutex<Shared>>::default();
    let hub = Hub { client: Uuid::new_v4().to_string(), app: std::env::var("__CFBundleIdentifier").ok(), shared: shared.clone() };
    let (post, posts) = channel();
    let posting = std::thread::spawn({
        let hub = hub.clone();
        move || posts.into_iter().for_each(|(path, body)| hub.post(path, body))
    });
    let agent = agent.map(|agent| agent.id);
    if let Some(agent) = &agent {
        let _ = post.send(("opening", json!({"agent": agent, "open": true})));
    }
    {
        let hub = hub.clone();
        std::thread::spawn(move || hub.listen(&tell));
    }

    let mut wrap = Wrap {
        typist: Typist::new(strange_enter(&std::fs::read(agents::claude_home().join("keybindings.json")).unwrap_or_default())),
        met: false,
        sees: "",
        ended: false,
        lost: false,
        last: None,
        view: reader(&size),
        start: Instant::now(),
        drawn: Instant::now(),
        suspend: None,
        focused: true,
        by_voice: false,
        own: false,
        guarded: Vec::new(),
        resting: None,
        shows: Shows::default(),
        agent: agent.clone(),
        client: hub.client.clone(),
        shared,
        into,
        post,
        master,
        raw,
        pid,
    };
    let status = wrap.go(&told);
    let started = wrap.met;
    let listed = wrap.lost.then(|| wrap.last.clone()).flatten();
    let long = wrap.start.elapsed() > Duration::from_secs(15);
    // The terminal is given back before anything is written in it.
    let Wrap { raw, post, shared, .. } = wrap;
    drop(raw);
    drop(folder);
    if let Some(agent) = agent {
        let _ = post.send(("opening", json!({"agent": agent, "open": false})));
    }
    if let Some(session) = shared.lock().unwrap().session.take().or(listed) {
        let _ = post.send(("bye", json!({"session": session, "client": hub.client})));
    }
    drop(post);
    let _ = posting.join();
    if !started && long && status.success() {
        eprintln!("{}", Say::NoHooks.text());
    }
    Ok(status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(1)))
}

/// `--as <agent>` is ours. The rest is for Claude Code, in the order it was written.
fn split(args: &[String]) -> Result<(Option<String>, Vec<String>)> {
    match args {
        [first, rest @ ..] if first == "--as" => match rest {
            [name, rest @ ..] if !name.starts_with('-') => Ok((Some(name.clone()), rest.to_vec())),
            _ => bail!("--as needs the name of the agent"),
        },
        [first, rest @ ..] if first.starts_with("--as=") => Ok((Some(first["--as=".len()..].to_owned()), rest.to_vec())),
        _ => Ok((None, args.to_vec())),
    }
}

fn no_chat(args: &[String]) -> bool {
    let command = args.first().is_some_and(|first| COMMANDS.split_whitespace().any(|command| command == first));
    // What comes after `--` is the person's words.
    let mut options = args.iter().take_while(|arg| *arg != "--");
    command || options.any(|arg| NO_CHAT.split_whitespace().any(|option| arg.split('=').next() == Some(option)))
}

/// The one the person would open by typing `claude`.
fn claude() -> PathBuf {
    if let Some(chosen) = std::env::var_os("CLARIM_CLAUDE") {
        return chosen.into();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).map(|folder| folder.join("claude")).find(|file| file.is_file()).unwrap_or_else(|| crate::rpc::find("claude"))
}

/// An agent that is not on the list yet enters it when its chat opens.
fn known_or_new(name: &str) -> Result<Agent> {
    let list = agents::load()?;
    if let Some(agent) = list.into_iter().find(|agent| agent.is(name)) {
        if agent.app != App::Claude {
            bail!("{} is not an agent of Claude", agent.name);
        }
        return Ok(agent);
    }
    let agent = json!({"id": "", "name": name, "app": "claude", "session": Uuid::new_v4().to_string()});
    agents::keep(serde_json::from_value(agent)?)
}

/// The plugin of this terminal: its hooks, and the door they knock on. Only this user can enter it.
struct Folder(PathBuf);

impl Folder {
    fn new(agent: Option<&Agent>) -> Result<Self> {
        let all = agents::home().join("terminals");
        // The ones that ended without cleaning up after themselves.
        for old in std::fs::read_dir(&all).into_iter().flatten().flatten() {
            let pid = old.file_name().to_str().and_then(|name| name.parse().ok());
            if pid.is_some_and(|pid| kill(Pid::from_raw(pid), None) == Err(nix::errno::Errno::ESRCH)) {
                drop(Folder(old.path()));
            }
        }
        let mut folder = all.join(std::process::id().to_string());
        // The address of a door has at most 104 letters.
        if folder.as_os_str().len() > 90 {
            folder = std::env::temp_dir().join(format!("clarim-{}", Uuid::new_v4().simple()));
        }
        let made = |path: &Path| std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path);
        drop(Folder(folder.clone()));
        made(&folder.join(".claude-plugin"))?;
        made(&folder.join("hooks"))?;
        let write = |name: &str, value: Value| -> Result<()> {
            let mut file = std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(folder.join(name))?;
            Ok(file.write_all(value.to_string().as_bytes())?)
        };
        let us = std::env::current_exe()?;
        let mut plugin = json!({"name": "clarim-terminal", "version": env!("CARGO_PKG_VERSION"), "description": "Talk to this chat with Clarim"});
        // An agent can call the others from here, without anything to set up.
        if let Some(agent) = agent {
            plugin["mcpServers"] = json!({"clarim": {"command": us, "args": ["mcp", "--agent", agent.id]}});
        }
        write(".claude-plugin/plugin.json", plugin)?;
        let hook = json!({"type": "command", "command": us, "args": ["claude-hook", folder.join("door")], "timeout": 20});
        let hooks: serde_json::Map<String, Value> = EVENTS
            .iter()
            .map(|event| {
                let group = if *event == "Notification" { json!({"matcher": "permission_prompt", "hooks": [hook]}) } else { json!({"hooks": [hook]}) };
                ((*event).to_owned(), json!([group]))
            })
            .collect();
        let mut hooks = json!({"hooks": hooks});
        if hears_early() {
            let knock = json!([us, "claude-hook", folder.join("door")]);
            std::fs::write(folder.join("hooks/first.js"), format!("{}\nconst KNOCK = {knock}\n", include_str!("first.js")))?;
            hooks["modules"] = json!(["./first.js"]);
        }
        write("hooks/hooks.json", hooks)?;
        Ok(Self(folder))
    }
}

/// This Claude Code can tell us the text while it is written. In an older one, the voice only starts later.
fn hears_early() -> bool {
    let said = Command::new(claude()).arg("--version").stdin(Stdio::null()).output();
    said.is_ok_and(|said| at_least(&String::from_utf8_lossy(&said.stdout), [2, 1, 332]))
}

/// The person gave Enter another job in the prompt.
fn strange_enter(keys: &[u8]) -> bool {
    let keys: Value = serde_json::from_slice(keys).unwrap_or_default();
    let blocks = keys["bindings"].as_array().into_iter().flatten().filter(|block| matches!(block["context"].as_str(), Some("Chat" | "Global")));
    blocks.filter_map(|block| block["bindings"].as_object()).flatten().any(|(key, _)| matches!(key.to_lowercase().as_str(), "enter" | "return"))
}

/// `2.1.354 (Claude Code)`
fn at_least(said: &str, wanted: [u32; 3]) -> bool {
    let mut numbers = said.split([' ', '.', '\n']).map(|part| part.parse::<u32>().ok());
    let mut number = || numbers.next().flatten();
    let (Some(first), Some(second), Some(third)) = (number(), number(), number()) else { return false };
    [first, second, third] >= wanted
}

impl Drop for Folder {
    fn drop(&mut self) {
        // Claude Code also writes in it. The name is always one that was made here.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The other side of the door: Claude Code runs this at each event, with the event as input.
pub fn hook(door: &str) -> Result<()> {
    let mut event = Vec::new();
    std::io::stdin().read_to_end(&mut event)?;
    let mut answer = Vec::new();
    // Without the terminal there is nobody to tell, and Claude goes on.
    if let Ok(mut stream) = UnixStream::connect(door) {
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        if stream.write_all(&event).and_then(|()| stream.shutdown(std::net::Shutdown::Write)).is_ok() {
            let _ = stream.read_to_end(&mut answer);
        }
    }
    Ok(std::io::stdout().write_all(&answer)?)
}

fn hear_hooks(listener: UnixListener, tell: Sender<Event>) {
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let tell = tell.clone();
            std::thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut raw = Vec::new();
                if stream.read_to_end(&mut raw).is_ok()
                    && let Ok(event) = serde_json::from_slice(&raw)
                {
                    let _ = tell.send(Event::Told(event, stream));
                }
            });
        }
    });
}

fn pump(mut from: impl Read + Send + 'static, tell: Sender<Event>, event: fn(Vec<u8>) -> Event, end: fn() -> Event) {
    std::thread::spawn(move || {
        let mut buffer = vec![0; 64 * 1024];
        loop {
            match from.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    if tell.send(event(buffer[..count].to_vec())).is_err() {
                        return;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = tell.send(end());
    });
}

fn signals(tell: Sender<Event>) -> Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let (mut size, mut end, mut hangup, mut stop, mut quit) = {
        let _inside = runtime.enter();
        let on = |kind| signal(kind);
        (on(SignalKind::window_change())?, on(SignalKind::terminate())?, on(SignalKind::hangup())?, on(SignalKind::interrupt())?, on(SignalKind::quit())?)
    };
    std::thread::spawn(move || {
        runtime.block_on(async {
            loop {
                let event = tokio::select! {
                    _ = size.recv() => Event::Resized,
                    _ = end.recv() => Event::Hangup(Signal::SIGTERM),
                    // Not from the keyboard: there, they go to Claude as keys.
                    _ = stop.recv() => Event::Hangup(Signal::SIGTERM),
                    _ = quit.recv() => Event::Hangup(Signal::SIGTERM),
                    _ = hangup.recv() => Event::Hangup(Signal::SIGHUP),
                };
                if tell.send(event).is_err() {
                    return;
                }
            }
        });
    });
    Ok(())
}

fn size_of(screen: &std::io::Stdin) -> Winsize {
    let mut size = Winsize { ws_row: 0, ws_col: 0, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: the pointer is to a `winsize`, as the call wants.
    if unsafe { libc::ioctl(screen.as_raw_fd(), libc::TIOCGWINSZ, &mut size) } == -1 || size.ws_row == 0 || size.ws_col == 0 {
        (size.ws_row, size.ws_col) = (24, 80);
    }
    size
}

/// With `CLARIM_TRACE`, the log tells each step, for when something is wrong in a terminal. Never the words.
/// Other agents of the chat are still at work: "two of three are ready" is not worth reading. A server left running does
/// not end, so it is not waited for.
fn more_to_come(stop: &Value) -> bool {
    let running = |task: &Value| task["status"] == "running" && task["type"] == "subagent";
    stop["background_tasks"].as_array().is_some_and(|tasks| tasks.iter().any(running))
}

fn trace(line: impl FnOnce() -> String) {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("CLARIM_TRACE").is_some());
    if *ON {
        crate::log::write(&format!("terminal: {}", line()));
    }
}

fn sides(size: &Winsize) -> (NonZeroU16, NonZeroU16) {
    let least = |side| NonZeroU16::new(side).unwrap_or(NonZeroU16::MIN);
    (least(size.ws_row), least(size.ws_col))
}

fn reader(size: &Winsize) -> vt100::Parser {
    let (rows, columns) = sides(size);
    vt100::Parser::new(rows, columns, 0)
}

/// The person's terminal, handed over to Claude. However this ends, it goes back to what it was.
struct Raw(Termios);

impl Raw {
    fn new() -> Result<Self> {
        let raw = Self(termios::tcgetattr(std::io::stdin())?);
        raw.enter()?;
        // This terminal shows Claude. A failure in reading the screen is caught, and any other ends in the log.
        std::panic::set_hook(Box::new(|info| crate::log::write(&format!("panic: {info}"))));
        Ok(raw)
    }

    fn enter(&self) -> Result<()> {
        let mut raw = self.0.clone();
        termios::cfmakeraw(&mut raw);
        Ok(termios::tcsetattr(std::io::stdin(), SetArg::TCSANOW, &raw)?)
    }

    fn leave(&self) {
        let _ = termios::tcsetattr(std::io::stdin(), SetArg::TCSANOW, &self.0);
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        self.leave();
    }
}

/// The pieces of a message can come out of order: each hook is a program of its own.
#[derive(Default)]
struct Shows {
    message: String,
    next: u64,
    early: BTreeMap<u64, (String, bool)>,
}

impl Shows {
    fn take(&mut self, event: &Value) -> Vec<Hook> {
        let (message, index) = (event["message_id"].as_str().unwrap_or_default(), event["index"].as_u64().unwrap_or(0));
        if self.message != message {
            *self = Self { message: message.to_owned(), ..Self::default() };
        }
        self.early.insert(index, (event["delta"].as_str().unwrap_or_default().to_owned(), event["final"] == true));
        let mut out = Vec::new();
        while let Some((text, last)) = self.early.remove(&self.next) {
            self.next += 1;
            out.push(Hook::Shows { message: self.message.clone(), text, last });
        }
        out
    }
}

struct Wrap {
    typist: Typist,
    /// A conversation opened here, and its hooks ran.
    met: bool,
    /// For the trace.
    sees: &'static str,
    /// It said goodbye.
    ended: bool,
    /// It is not known which conversation is on the screen.
    lost: bool,
    /// The last one that was here.
    last: Option<String>,
    view: vt100::Parser,
    start: Instant,
    /// When Claude last drew.
    drawn: Instant,
    /// When the person asked to suspend.
    suspend: Option<Instant>,
    /// Whether the person is in this terminal, as Claude knows it.
    focused: bool,
    /// The last thing the person said here was by voice: what the chat finds out later is for their ears too.
    by_voice: bool,
    /// The turn began by itself, because work it had left running ended.
    own: bool,
    /// Tools held back until the message is in.
    guarded: Vec<(UnixStream, bool)>,
    /// The end of a step, while something is going in.
    resting: Option<UnixStream>,
    shows: Shows,
    agent: Option<String>,
    client: String,
    shared: Arc<Mutex<Shared>>,
    into: Sender<Vec<u8>>,
    post: Sender<(&'static str, Value)>,
    master: OwnedFd,
    raw: Raw,
    pid: Pid,
}

impl Wrap {
    fn go(&mut self, told: &Receiver<Event>) -> ExitStatus {
        let mut ended: Option<(ExitStatus, Instant)> = None;
        let mut leaving: Option<Instant> = None;
        let mut silent = false;
        loop {
            let hurry = self.typist.busy() || ended.is_some();
            let event = told.recv_timeout(Duration::from_millis(if hurry { 25 } else { 1000 }));
            match event {
                Ok(Event::Out(bytes)) => self.drew(&bytes),
                Ok(Event::OutEnd) => silent = true,
                Ok(Event::Keys(keys)) => {
                    trace(|| format!("{} bytes from the keyboard", keys.len()));
                    if keys == [0x1a] || keys.starts_with(b"\x1b[122;5") {
                        self.suspend = Some(Instant::now());
                    }
                    self.step(In::Keys(keys));
                }
                Ok(Event::Told(event, stream)) => self.told(&event, stream),
                Ok(Event::Message(message, session)) => {
                    if self.shared.lock().unwrap().session.as_ref() == Some(&session) {
                        self.step(In::Message(message));
                    } else {
                        // The person changed the conversation as it came.
                        self.end(&message.id, "", Some(Say::ChatClosed.text()));
                    }
                }
                Ok(Event::NewHub) => {
                    let gone = self.typist.holding();
                    self.step(In::Gone(gone));
                }
                Ok(Event::Resized) => self.resize(),
                Ok(Event::Hangup(signal)) => {
                    trace(|| signal.to_string());
                    let _ = kill(self.pid, signal);
                    leaving.get_or_insert_with(Instant::now);
                }
                Ok(Event::Exit(status)) => {
                    trace(|| status.to_string());
                    ended = Some((status, Instant::now()));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => unreachable!("the signals hold the other end"),
            }
            // What Claude started and left running keeps its terminal open. The last things Claude drew, which give the
            // person's terminal back, can still be on their way.
            if let Some((status, when)) = ended
                && (silent
                    || when.elapsed() > Duration::from_millis(300)
                        && (self.drawn.elapsed() > Duration::from_millis(100) || when.elapsed() > Duration::from_secs(3)))
            {
                self.tidy();
                return status;
            }
            if leaving.is_some_and(|since| since.elapsed() > Duration::from_secs(5)) {
                let _ = kill(self.pid, Signal::SIGKILL);
            }
            if self.typist.busy() {
                self.step(In::Tick);
            }
            if self.resting.is_some() && !self.typist.rests(self.start.elapsed()) {
                self.typist.go(self.start.elapsed());
                self.resting = None;
            }
            if !self.guarded.is_empty() && !self.typist.guards(self.start.elapsed()) {
                for (_stream, inner) in std::mem::take(&mut self.guarded) {
                    self.step(In::Hook(Hook::Tool { inner }));
                }
            }
        }
    }

    /// Claude puts the terminal back as it was when it ends, but not when it is killed.
    fn tidy(&self) {
        let screen = self.view.screen();
        let left =
            screen.alternate_screen() || screen.hide_cursor() || screen.bracketed_paste() || screen.mouse_protocol_mode() != vt100::MouseProtocolMode::None;
        if left {
            let first = if screen.alternate_screen() { "\x1b[?1049l" } else { "" };
            // The mouse, the focus, the paste, the colors, the cursor and the keys.
            let _ = write!(std::io::stdout(), "{first}\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1004l\x1b[?2004l\x1b[0m\x1b[?25h\x1b[<u\r\n");
            let _ = std::io::stdout().flush();
        }
    }

    fn drew(&mut self, bytes: &[u8]) {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(bytes).and_then(|()| out.flush());
        drop(out);
        self.drawn = Instant::now();
        self.read(|view| view.process(bytes));
        if !self.lost && self.met && typist::list_of_chats(self.view.screen()) {
            self.lose();
        }
        // Claude Code gives the terminal back and stops itself. Here nobody would bring it back but us.
        if self.suspend.is_some_and(|when| when.elapsed() < Duration::from_secs(3)) && !self.view.screen().bracketed_paste() {
            self.suspend = None;
            self.raw.leave();
            // Nobody hears while it is stopped, and whoever speaks to the agent is told at once. A question that is
            // already here waits, as the person can be back in a moment.
            let session = if self.typist.holding().is_empty() { self.shared.lock().unwrap().session.take() } else { None };
            if let Some(session) = &session {
                if let Some(agent) = &self.agent {
                    let _ = self.post.send(("opening", json!({"agent": agent, "open": false})));
                }
                let _ = self.post.send(("bye", json!({"session": session, "client": self.client})));
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = raise(Signal::SIGTSTP);
            // Here again, after `fg`.
            let _ = self.raw.enter();
            let _ = kill(self.pid, Signal::SIGCONT);
            if session.is_some() {
                self.shared.lock().unwrap().session = session;
            }
            self.resize();
        }
    }

    /// The reader of the screen can fail on a strange sequence. Then the screen is unknown until it is drawn again.
    fn read(&mut self, act: impl FnOnce(&mut vt100::Parser)) {
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| act(&mut self.view)));
        if done.is_err() {
            self.view = reader(&size_of(&std::io::stdin()));
        }
    }

    fn resize(&mut self) {
        let size = size_of(&std::io::stdin());
        let (rows, columns) = sides(&size);
        self.read(|view| view.screen_mut().set_size(rows, columns));
        // SAFETY: the pointer is to a `winsize`, as the call wants.
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &size) };
    }

    fn told(&mut self, event: &Value, mut stream: UnixStream) {
        let name = event["hook_event_name"].as_str().unwrap_or_default();
        trace(|| format!("{name} {} {}", event["session_id"], event["source"]));
        // An agent that works for this chat stops and speaks too. Its questions do show here.
        let inner = event["agent_id"].is_string();
        if inner && !matches!(name, "PreToolUse" | "PermissionRequest" | "Notification") {
            return;
        }
        let session = event["session_id"].as_str().unwrap_or_default();
        let current = self.shared.lock().unwrap().session.clone();
        match name {
            "SessionStart" => {
                self.met = true;
                let source = event["source"].as_str().unwrap_or_default();
                if current.is_some() && !self.ended {
                    // The same conversation, made shorter.
                    if current.as_deref() == Some(session) {
                        return;
                    }
                    // Nobody left the one that was here: it went to the background, and goes on there under another id.
                    self.lose();
                }
                if self.lost {
                    if source == "fork" && self.follow(session) {
                        let _ = self.post.send(("bye", json!({"session": session, "client": self.client, "listed": true})));
                    }
                    return;
                }
                self.opened(session, source == "clear");
            }
            // The person wrote, so this is the conversation on the screen.
            "UserPromptSubmit" if self.lost && !inner => {
                self.opened(session, false);
                self.step(In::Hook(Hook::Started));
            }
            _ if current.as_deref() != Some(session) => return,
            "SessionEnd" => self.ended = true,
            _ => {}
        }
        let words = |key: &str| event[key].as_str().unwrap_or_default().to_owned();
        let hooks = match name {
            "SessionStart" => vec![Hook::Started],
            "UserPromptSubmit" => {
                let text = words("prompt");
                let entering = self.typist.entering(&text).map(|message| message.agent);
                self.own = entering.is_none() && text.starts_with(WORK_ENDED);
                if !self.own && entering != Some(true) {
                    self.by_voice = entering.is_some();
                }
                if entering == Some(false) {
                    let rules = json!({"hookSpecificOutput": {"hookEventName": "UserPromptSubmit", "additionalContext": SPOKEN}});
                    let _ = stream.write_all(rules.to_string().as_bytes());
                }
                vec![Hook::Took(text)]
            }
            "PreToolUse" if self.typist.guards(self.start.elapsed()) => {
                self.guarded.push((stream, inner));
                vec![]
            }
            "PreToolUse" => vec![Hook::Tool { inner }],
            "PostToolBatch" => {
                self.resting = Some(stream);
                vec![Hook::Rested]
            }
            "PermissionRequest" | "Notification" => vec![Hook::Asks],
            "MessageDisplay" => self.shows.take(event),
            "FirstWords" => vec![Hook::Shows { message: words("turn_id"), text: words("text"), last: true }],
            "Stop" if self.own && !self.typist.awaited() => {
                if self.by_voice && !more_to_come(event) {
                    let _ = self.post.send(("news", json!({"session": session, "text": words("last_assistant_message")})));
                }
                vec![Hook::Stopped(words("last_assistant_message"))]
            }
            "Stop" => vec![Hook::Stopped(words("last_assistant_message"))],
            // A conversation that is too long has no word of its own.
            "StopFailure" if words("last_assistant_message").starts_with("Prompt is too long") => vec![Hook::Failed("prompt_too_long".into())],
            "StopFailure" => vec![Hook::Failed(words("error"))],
            "Interrupt" => vec![Hook::Interrupted],
            // `/clear` and `/resume` end one conversation and start another.
            "SessionEnd" => vec![Hook::Ended],
            _ => vec![],
        };
        for hook in hooks {
            self.step(In::Hook(hook));
        }
    }

    /// A conversation opened here. The face goes with the person who cleared the chat, and not with the one who went
    /// to another chat, unless this terminal was opened for the agent.
    fn opened(&mut self, session: &str, cleared: bool) {
        (self.ended, self.lost) = (false, false);
        let before = self.shared.lock().unwrap().session.replace(session.to_owned());
        if before.as_deref() == Some(session) {
            return;
        }
        let stays = (cleared || self.agent.is_some()) && self.follow(session);
        if let Some(before) = &before {
            let _ = self.post.send(("bye", json!({"session": before, "client": self.client, "to": stays.then_some(session)})));
        }
        if !stays {
            self.empty(Say::ChatClosed);
        }
        self.last = Some(session.to_owned());
    }

    /// The agent of the conversation that was here lives in this one from now on.
    fn follow(&mut self, session: &str) -> bool {
        let find = |agent: &Agent| match &self.agent {
            Some(id) => agent.id == *id,
            None => agent.app == App::Claude && Some(&agent.session) == self.last.as_ref(),
        };
        let found = agents::load().ok().and_then(|list| list.into_iter().find(find));
        self.last = Some(session.to_owned());
        match found.map(|agent| agents::keep(Agent { session: session.to_owned(), ..agent })) {
            Some(Err(error)) => crate::log::write(&format!("terminal: the agent did not move: {error}")),
            Some(Ok(_)) => return true,
            None => {}
        }
        false
    }

    /// With the list of background chats open, the next prompt can be of any chat. Nothing is typed until the person
    /// writes in one, and then it is known which.
    fn lose(&mut self) {
        self.lost = true;
        self.step(In::Hook(Hook::Ended));
        self.empty(Say::ChatInList);
        if let Some(session) = self.shared.lock().unwrap().session.take() {
            let _ = self.post.send(("bye", json!({"session": session, "client": self.client, "listed": true})));
        }
    }

    /// What was said to a chat that is not here any more.
    fn empty(&mut self, why: Say) {
        let queue = self.typist.queued();
        for id in &queue {
            self.end(id, "", Some(why.text()));
        }
        self.step(In::Gone(queue));
    }

    fn step(&mut self, event: In) {
        let linked = self.shared.lock().unwrap().heard.is_some_and(|heard| heard.elapsed() < CUT_OFF);
        let now = Now {
            at: self.start.elapsed(),
            prompt: if self.typist.busy() || matches!(event, In::Message(_)) {
                typist::prompt(self.view.screen(), self.focused, self.typist.untouched())
            } else {
                Prompt::Away
            },
            still: self.drawn.elapsed(),
            linked,
        };
        let sees = match &now.prompt {
            Prompt::Away => "no prompt",
            Prompt::Empty => "an empty prompt",
            Prompt::Holds { .. } => "words in the prompt",
        };
        if self.typist.busy() && self.sees != sees {
            self.sees = sees;
            trace(|| format!("sees {sees}, still for {} ms", now.still.as_millis()));
        }
        for step in self.typist.step(&now, event) {
            trace(|| step.name().to_owned());
            match step {
                Do::Write(bytes) => drop(self.into.send(bytes)),
                Do::Keys(keys) => {
                    self.focused = typist::focus(&keys).unwrap_or(self.focused);
                    drop(self.into.send(keys));
                }
                Do::Queued(id) => drop(self.post.send(("say", json!({"id": id, "state": "queued"})))),
                Do::Began(id) => drop(self.post.send(("say", json!({"id": id, "state": "began"})))),
                Do::Waits(id) => drop(self.post.send(("say", json!({"id": id, "state": "waiting"})))),
                Do::Said { id, text } => drop(self.post.send(("say", json!({"id": id, "text": text})))),
                Do::Answer { id, text } => self.end(&id, &text, None),
                Do::Fail { id, why } => self.end(&id, "", Some(why.text())),
                Do::Broke { id, why } => self.end(&id, "", Some(&why)),
            }
        }
    }

    fn end(&self, id: &str, text: &str, error: Option<&str>) {
        self.shared.lock().unwrap().holding.retain(|other| other != id);
        let _ = self.post.send(("answer", json!({"id": id, "text": text, "error": error})));
    }
}

/// The Clarim that is open on this computer.
#[derive(Clone)]
struct Hub {
    /// Two terminals in the same chat are two clients.
    client: String,
    /// The program this terminal is in, for the button that shows the chat.
    app: Option<String>,
    shared: Arc<Mutex<Shared>>,
}

impl Hub {
    fn door() -> Option<(String, String, Value)> {
        let raw = std::fs::read_to_string(agents::home().join("hub.json")).ok()?;
        let door: Value = serde_json::from_str(&raw).ok()?;
        Some((format!("http://127.0.0.1:{}/claude", door["port"]), door["token"].as_str()?.to_owned(), door))
    }

    fn post(&self, path: &str, body: Value) {
        for _ in 0..3 {
            let Some((url, token, door)) = Self::door() else { return };
            let http = crate::mcp::local(10);
            if crate::mcp::there(&http, &door).is_ok() && http.post(format!("{url}/{path}")).header("x-clarim-token", token).send_json(&body).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Never ends: takes the messages for the chat that is open here.
    fn listen(&self, tell: &Sender<Event>) {
        let http = crate::mcp::local(40);
        let cwd = std::env::current_dir().unwrap_or_default();
        let mut last = None;
        loop {
            let (session, holding) = {
                let shared = self.shared.lock().unwrap();
                (shared.session.clone(), shared.holding.clone())
            };
            let Some(session) = session else {
                std::thread::sleep(Duration::from_millis(300));
                continue;
            };
            let Some((url, token, door)) = Self::door() else {
                std::thread::sleep(Duration::from_secs(3));
                continue;
            };
            if last.as_ref().is_some_and(|last| *last != token) {
                self.shared.lock().unwrap().holding.clear();
                if tell.send(Event::NewHub).is_err() {
                    return;
                }
                last = Some(token);
                continue;
            }
            let body = json!({"session": session, "holding": holding, "client": self.client, "app": self.app, "cwd": cwd});
            let reply = http.post(format!("{url}/next")).header("x-clarim-token", &token).send_json(&body).ok();
            last = Some(token);
            let message = match reply.filter(|reply| crate::mcp::proven(&door, reply)) {
                Some(mut reply) if reply.status() == 200 => reply.body_mut().read_json::<Value>().ok(),
                Some(reply) if reply.status() == 204 => {
                    self.shared.lock().unwrap().heard = Some(Instant::now());
                    continue;
                }
                _ => None,
            };
            // Clarim is closed, or another program has its door now.
            let Some((id, text, message)) = message.as_ref().and_then(|m| Some((m["id"].as_str()?, m["text"].as_str()?, m))) else {
                std::thread::sleep(Duration::from_secs(3));
                continue;
            };
            {
                let mut shared = self.shared.lock().unwrap();
                shared.heard = Some(Instant::now());
                shared.holding.push(id.to_owned());
            }
            let message = Message { id: id.to_owned(), text: text.to_owned(), agent: message["from"].is_string() };
            if tell.send(Event::Message(message, session)).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn enter_with_another_job_is_noticed() {
        let keys = |context: &str, key: &str| json!({"bindings": [{"context": context, "bindings": {key: "chat:newline"}}]}).to_string();
        assert!(strange_enter(keys("Chat", "enter").as_bytes()));
        assert!(strange_enter(keys("Chat", "Return").as_bytes()));
        for usual in [keys("Chat", "ctrl+x enter"), keys("Confirmation", "enter"), String::new(), "{broken".into()] {
            assert!(!strange_enter(usual.as_bytes()), "{usual}");
        }
    }

    #[test]
    fn an_old_claude_is_left_as_it_is() {
        for (said, new) in [
            ("2.1.354 (Claude Code)\n", true),
            ("2.1.332\n", true),
            ("2.1.331 (Claude Code)", false),
            ("2.0.999", false),
            ("3.0.0", true),
            ("", false),
            ("dev", false),
        ] {
            assert_eq!(at_least(said, [2, 1, 332]), new, "{said}");
        }
    }

    #[test]
    fn only_a_chat_is_wrapped() {
        for line in ["mcp list", "-p hi", "--print", "--version", "--resume x --bg", "doctor", "--cloud=x"] {
            assert!(no_chat(&words(line)), "{line}");
        }
        for line in ["", "--resume x", "-c", "hello there", "--model opus update", "-- -p"] {
            assert!(!no_chat(&words(line)), "{line}");
        }
    }

    #[test]
    fn only_other_agents_are_waited_for() {
        let task = |kind: &str, status: &str| json!({"type": kind, "status": status});
        let stop = |tasks: &[Value]| json!({"background_tasks": tasks});
        assert!(more_to_come(&stop(&[task("shell", "running"), task("subagent", "running")])));
        assert!(!more_to_come(&stop(&[task("shell", "running"), task("subagent", "completed")])));
        assert!(!more_to_come(&stop(&[])) && !more_to_come(&json!({})));
    }

    #[test]
    fn the_agent_is_ours_and_the_rest_is_not() {
        assert_eq!(split(&words("--as Odin --resume --as")).unwrap(), (Some("Odin".into()), words("--resume --as")));
        assert_eq!(split(&words("--as=Odin")).unwrap(), (Some("Odin".into()), vec![]));
        assert_eq!(split(&words("--resume x")).unwrap(), (None, words("--resume x")));
        assert!(split(&words("--as --resume")).is_err());
    }

    #[test]
    fn pieces_out_of_order_are_read_in_order() {
        let mut shows = Shows::default();
        let piece = |message: &str, index: u64, last: bool| json!({"message_id": message, "index": index, "delta": index.to_string(), "final": last});
        assert!(shows.take(&piece("a", 1, false)).is_empty());
        let got: String = shows.take(&piece("a", 0, false)).iter().map(|h| if let Hook::Shows { text, .. } = h { text.as_str() } else { "" }).collect();
        assert_eq!(got, "01");
        assert_eq!(shows.take(&piece("b", 0, true)).len(), 1);
    }
}
