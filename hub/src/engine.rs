//! The speech models run in processes of their own: this program, started again with `--engine`. A graphics driver that
//! fails, or a model that hangs, takes only that process with it, and what was asked is tried once more in a new one.
//! After a while without use it is closed, and all of its memory goes back to the computer.
use crate::lang::Say;
use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const FLAG: &str = "--engine";
/// Unused for this long, an engine is closed. It opens again in less time than a phrase takes to be said.
const IDLE: Duration = Duration::from_secs(10 * 60);
/// More patience with one that has just started: opening may compile code for the graphics card, which takes many
/// seconds once after an update of the system.
const OPENING: Duration = Duration::from_secs(60);

/// After failing this many times in a row, the graphics card is left alone until the program opens again.
const FAILURES: u32 = 3;

/// It listens.
static EAR: Engine = Engine::new("ear", cfg!(target_os = "macos"));
/// It speaks.
static MOUTH: Engine = Engine::new("mouth", false);

/// Without `start`, as in the tests, the models run in this process.
static APART: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum Voices {
    Supertonic,
    Kokoro,
}

#[derive(Debug, Serialize, Deserialize)]
enum Ask {
    OpenEar,
    OpenMouth(Voices),
    Hear { rate: u32, call: bool },
    Speak { text: String, language: String, voice: String, faster: i32, from: Voices },
}

#[derive(Debug, Serialize, Deserialize)]
enum Reply {
    Open,
    Heard(String),
    Spoken { rate: u32 },
    Failed { why: String, say: Option<Say> },
}

type Answer = (Reply, Vec<f32>);

/// The first thing `main` does. In a process that is an engine, it never returns.
pub fn start() {
    if std::env::args().nth(1).as_deref() == Some(FLAG) {
        serve();
    }
    if !APART.swap(true, Ordering::Relaxed) {
        std::thread::spawn(|| {
            let idle = seconds("CLARIM_IDLE").unwrap_or(IDLE);
            loop {
                std::thread::sleep(idle / 10);
                EAR.rest(idle);
                MOUTH.rest(idle);
            }
        });
    }
}

/// What was said. `call` when it may be the beginning of a call by name. Blocking.
pub fn hear(sound: &[f32], rate: u32, call: bool) -> Result<String> {
    let long = Duration::from_secs_f32(sound.len() as f32 / rate as f32);
    // Without a graphics card it may only be slow, and is given all the time the floor waits.
    let patience = if EAR.on_graphics() { Duration::from_secs(30) + long / 2 } else { Duration::from_secs(180) };
    match EAR.ask(&Ask::Hear { rate, call }, sound, patience)? {
        (Reply::Heard(text), _) => Ok(text),
        (other, _) => bail!("the ear answered {other:?}"),
    }
}

/// The sample rate and the samples. Blocking.
pub fn speak(text: &str, language: &str, voice: &str, faster: i32, from: Voices) -> Result<(u32, Vec<f32>)> {
    let ask = Ask::Speak { text: text.into(), language: language.into(), voice: voice.into(), faster, from };
    match MOUTH.ask(&ask, &[], Duration::from_secs(60))? {
        (Reply::Spoken { rate }, samples) => Ok((rate, samples)),
        (other, _) => bail!("the mouth answered {other:?}"),
    }
}

/// Opens an engine ahead of its use. Blocking, and quick when it is open.
pub fn open_ear() -> Result<()> {
    EAR.ask(&Ask::OpenEar, &[], OPENING).map(drop)
}

pub fn open_mouth(voices: Voices) -> Result<()> {
    MOUTH.ask(&Ask::OpenMouth(voices), &[], OPENING).map(drop)
}

/// When the program quits.
pub fn close() {
    *EAR.process() = None;
    *MOUTH.process() = None;
    crate::stt::close();
}

struct Engine {
    name: &'static str,
    /// It uses the graphics card.
    graphics: bool,
    process: Mutex<Option<Process>>,
    /// In a row, with the graphics card.
    failures: AtomicU32,
}

impl Engine {
    const fn new(name: &'static str, graphics: bool) -> Self {
        Self { name, graphics, process: Mutex::new(None), failures: AtomicU32::new(0) }
    }

    fn process(&self) -> MutexGuard<'_, Option<Process>> {
        self.process.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    fn on_graphics(&self) -> bool {
        self.graphics && self.failures.load(Ordering::Relaxed) < FAILURES && std::env::var_os("CLARIM_CPU").is_none()
    }

    /// One at a time. When an engine fails, what was asked is tried once more, without the graphics card.
    fn ask(&self, ask: &Ask, sound: &[f32], patience: Duration) -> Result<Answer> {
        if !APART.load(Ordering::Relaxed) {
            return answer(ask, sound);
        }
        let mut process = self.process();
        let mut graphics = self.on_graphics();
        for again in [false, true] {
            // The one that replaced a failure is slow. The next phrase goes back to the graphics card.
            let slow = graphics && process.as_ref().is_some_and(|open| !open.graphics);
            if let Some(open) = process.as_mut()
                && !open.alive()
            {
                crate::log::write(&format!("engine {}: ended while it waited. {}", self.name, open.last_words()));
                *process = None;
            }
            let new = slow || process.is_none();
            if new {
                *process = Some(Process::start(self.name, graphics, again)?);
            }
            let patience = seconds("CLARIM_PATIENCE").unwrap_or(if new { patience + OPENING } else { patience });
            let (open, start) = (process.as_mut().expect("just started"), Instant::now());
            let ended = match open.ask(ask, sound, patience) {
                Ok((reply, sound)) => {
                    if graphics && matches!(reply, Reply::Heard(_)) {
                        self.failures.store(0, Ordering::Relaxed);
                    }
                    return self.worded(reply, sound);
                }
                Err(ended) => ended,
            };
            let what = if ended { "ended" } else { "hung" };
            crate::log::write(&format!("engine {}: {what} after {:.1?}. {}", self.name, start.elapsed(), open.last_words()));
            *process = None;
            if graphics {
                self.failures.fetch_add(1, Ordering::Relaxed);
            } else if again || !ended {
                // One that is slow without the graphics card would only be slow again.
                break;
            }
            graphics = false;
        }
        bail!(Say::Broke)
    }

    fn worded(&self, reply: Reply, sound: Vec<f32>) -> Result<Answer> {
        match reply {
            Reply::Failed { why, say: None } => bail!(why),
            Reply::Failed { why, say: Some(say) } => {
                if why != say.to_string() {
                    crate::log::write(&format!("engine {}: {why}", self.name));
                }
                bail!(say)
            }
            reply => Ok((reply, sound)),
        }
    }

    fn rest(&self, idle: Duration) {
        if let Ok(mut process) = self.process.try_lock()
            && process.as_ref().is_some_and(|process| process.used.elapsed() > idle)
        {
            *process = None;
        }
    }
}

struct Process {
    /// It may use the graphics card.
    graphics: bool,
    child: Child,
    input: ChildStdin,
    answers: Receiver<Answer>,
    /// The end of what it wrote about itself: a driver that fails says why right before.
    words: Arc<Mutex<VecDeque<String>>>,
    used: Instant,
}

impl Process {
    fn start(name: &str, graphics: bool, again: bool) -> Result<Self> {
        let mut command = crate::rpc::quiet(std::env::current_exe()?);
        command.args([FLAG, name]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if !graphics {
            command.env("CLARIM_CPU", "1");
        }
        if again {
            command.env_remove("CLARIM_FAULT");
        }
        let mut child = command.spawn().context("starting an engine")?;
        let input = child.stdin.take().context("no way in")?;
        let mut output = BufReader::new(child.stdout.take().context("no way out")?);
        let mut errors = BufReader::new(child.stderr.take().context("no errors")?);
        let (send, answers) = channel();
        std::thread::spawn(move || {
            while let Ok(Some(answer)) = read(&mut output) {
                if send.send(answer).is_err() {
                    break;
                }
            }
        });
        let words = Arc::<Mutex<VecDeque<String>>>::default();
        let kept = words.clone();
        std::thread::spawn(move || {
            let mut line = Vec::new();
            while errors.read_until(b'\n', &mut line).is_ok_and(|count| count > 0) {
                let text = String::from_utf8_lossy(&line).trim_end().to_owned();
                line.clear();
                if let Some(text) = text.strip_prefix(crate::log::MARK) {
                    crate::log::write(text);
                    continue;
                }
                if std::env::var_os("CLARIM_TRACE").is_some() {
                    eprintln!("{text}");
                }
                let mut kept = kept.lock().unwrap();
                kept.push_back(text);
                if kept.len() > 8 {
                    kept.pop_front();
                }
            }
        });
        Ok(Self { graphics, child, input, answers, words, used: Instant::now() })
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// The error says whether it ended. If not, it hung.
    fn ask(&mut self, ask: &Ask, sound: &[f32], patience: Duration) -> Result<Answer, bool> {
        write(&mut self.input, ask, sound).map_err(|_| true)?;
        let answer = self.answers.recv_timeout(patience).map_err(|error| error == RecvTimeoutError::Disconnected);
        self.used = Instant::now();
        answer
    }

    fn last_words(&self) -> String {
        // What it wrote last may still be on the way.
        std::thread::sleep(Duration::from_millis(50));
        self.words.lock().unwrap().iter().map(String::as_str).collect::<Vec<_>>().join(" | ")
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn seconds(name: &str) -> Option<Duration> {
    std::env::var(name).ok()?.parse().ok().map(Duration::from_secs_f32)
}

/// What an engine does, until the program that started it closes the way in or ends.
fn serve() -> ! {
    crate::log::for_engine();
    let mut output = own_output();
    let (send, asked) = channel::<(Ask, Vec<f32>)>();
    std::thread::spawn(move || {
        let mut input = BufReader::new(std::io::stdin().lock());
        while let Ok(Some(ask)) = read(&mut input) {
            if send.send(ask).is_err() {
                break;
            }
        }
        leave();
    });
    while let Ok((ask, sound)) = asked.recv() {
        if matches!(ask, Ask::Hear { .. } | Ask::Speak { .. }) {
            fail_on_purpose();
        }
        let (reply, samples) = answer(&ask, &sound).unwrap_or_else(|error| {
            let say = error.downcast_ref().copied();
            (Reply::Failed { why: format!("{error:#}"), say }, Vec::new())
        });
        if write(&mut output, &reply, &samples).is_err() {
            break;
        }
    }
    leave()
}

fn answer(ask: &Ask, sound: &[f32]) -> Result<Answer> {
    let reply = match ask {
        Ask::OpenEar => crate::stt::warm().map(|()| Reply::Open),
        Ask::OpenMouth(Voices::Supertonic) => crate::local::warm().map(|()| Reply::Open),
        Ask::OpenMouth(Voices::Kokoro) => crate::kokoro::warm().map(|()| Reply::Open),
        Ask::Hear { rate, call: true } => crate::stt::transcribe_call(sound, *rate).map(Reply::Heard),
        Ask::Hear { rate, call: false } => crate::stt::transcribe(sound, *rate).map(Reply::Heard),
        Ask::Speak { text, language, voice, faster, from } => {
            let (rate, samples) = match from {
                Voices::Supertonic => crate::local::synthesize(text, language, voice, *faster)?,
                Voices::Kokoro => (crate::kokoro::RATE, crate::kokoro::synthesize(text, language, voice, *faster)?),
            };
            return Ok((Reply::Spoken { rate }, samples));
        }
    };
    Ok((reply?, Vec::new()))
}

/// To test a driver that fails: `CLARIM_FAULT=end` or `hang`. The engine that replaces a failed one does not have it.
fn fail_on_purpose() {
    match std::env::var("CLARIM_FAULT").as_deref() {
        Ok("end") => {
            // Not `abort`, which would leave a crash report on the computer.
            eprintln!("failed on purpose");
            std::process::exit(1)
        }
        Ok("hang") => std::thread::sleep(Duration::from_secs(3600)),
        _ => {}
    }
}

/// The libraries sometimes write to the output, which would mix with the answers. From here on, that goes to the errors.
fn own_output() -> File {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        let own = std::io::stdout().as_fd().try_clone_to_owned().expect("an engine needs its output");
        let _ = nix::unistd::dup2_stdout(std::io::stderr());
        own.into()
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        std::io::stdout().as_handle().try_clone_to_owned().expect("an engine needs its output").into()
    }
}

/// At once, even in the middle of something. The graphics library complains when a model is still open at a normal end.
fn leave() -> ! {
    #[cfg(unix)]
    // SAFETY: it only ends the process.
    unsafe {
        nix::libc::_exit(0)
    }
    #[cfg(not(unix))]
    std::process::exit(0)
}

/// The length and the words, in JSON, then the length and the sound.
fn write(to: &mut impl Write, words: &impl Serialize, sound: &[f32]) -> Result<()> {
    let words = serde_json::to_vec(words)?;
    let mut bytes = Vec::with_capacity(8 + words.len() + sound.len() * 4);
    bytes.extend(u32::try_from(words.len())?.to_le_bytes());
    bytes.extend(words);
    bytes.extend(u32::try_from(sound.len())?.to_le_bytes());
    bytes.extend(sound.iter().flat_map(|sample| sample.to_le_bytes()));
    to.write_all(&bytes)?;
    Ok(to.flush()?)
}

/// `None` when the other side closed.
fn read<T: DeserializeOwned>(from: &mut impl Read) -> Result<Option<(T, Vec<f32>)>> {
    let mut length = [0; 4];
    if from.read_exact(&mut length).is_err() {
        return Ok(None);
    }
    let mut words = vec![0; u32::from_le_bytes(length) as usize];
    from.read_exact(&mut words)?;
    from.read_exact(&mut length)?;
    let mut sound = vec![0; u32::from_le_bytes(length) as usize * 4];
    from.read_exact(&mut sound)?;
    let sound = sound.as_chunks().0.iter().map(|bytes| f32::from_le_bytes(*bytes)).collect();
    Ok(Some((serde_json::from_slice(&words)?, sound)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read() {
        let mut wire = Vec::new();
        write(&mut wire, &Reply::Heard("Olá, ação".into()), &[]).unwrap();
        write(&mut wire, &Reply::Spoken { rate: 24_000 }, &[0.5, -1.0]).unwrap();
        let mut wire = wire.as_slice();
        assert!(matches!(read(&mut wire).unwrap().unwrap(), (Reply::Heard(text), sound) if text == "Olá, ação" && sound.is_empty()));
        assert!(matches!(read(&mut wire).unwrap().unwrap(), (Reply::Spoken { rate: 24_000 }, sound) if sound == [0.5, -1.0]));
        assert!(read::<Reply>(&mut wire).unwrap().is_none());
    }
}
