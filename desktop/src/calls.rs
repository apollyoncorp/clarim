//! Calling an agent by name, when the person turned it on. The microphone stays open, and nothing leaves the computer
//! until someone is called.
use crate::{Desk, mic};
use anyhow::Result;
use clarim_hub::floor::In;
use clarim_hub::lang::{self, Say, shown};
use clarim_hub::room::{self, Clean};
use clarim_hub::vad::RATE;
use clarim_hub::voice::{self, Audio};
use clarim_hub::wake::{self, Do, Wake};
use clarim_hub::{agents, engine, settings};
#[cfg(not(feature = "lab"))]
use cpal::traits::DeviceTrait;
use parking_lot::Mutex;
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

/// After the person lets go of the key, or an agent says hello, the room still carries it for a moment.
const ECHO: Duration = Duration::from_millis(400);
/// More than this in a minute is not a person: something is talking in a loop.
const MOST_CALLS: usize = 8;

enum Heard {
    /// With the moment it came from the microphone.
    Sound(Instant, Vec<f32>),
    Text {
        check: Check,
        text: String,
    },
}

/// The beginning of a phrase, to see whether it calls someone.
struct Check {
    phrase: u32,
    whole: bool,
    sound: Vec<f32>,
    began: Instant,
}

/// Never returns.
pub fn run(app: &AppHandle) {
    let mut before = String::new();
    loop {
        if settings::load().wake && !crate::lock::locked() {
            let now = listen(app).err().map(|error| format!("{error:#}")).unwrap_or_default();
            // Without a microphone, this fails every second.
            if !now.is_empty() && now != before {
                clarim_hub::log::write(&format!("calls: {now}"));
            }
            before = now;
        }
        // Nobody is left being listened to.
        app.state::<Desk>().tell(In::Deaf);
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The stream, its rate, and whether its microphone is still the one in use.
#[cfg(not(feature = "lab"))]
fn open(sound: Sender<Heard>) -> Result<(cpal::Stream, u32, impl Fn() -> bool)> {
    let device = mic::microphone()?;
    let chosen = device.id()?;
    let told = std::sync::Once::new();
    let (stream, rate) = mic::listen(
        &device,
        move |_, mono| drop(sound.send(Heard::Sound(Instant::now(), mono))),
        // Some systems say it again and again, as fast as they can: https://github.com/RustAudio/cpal/issues/1483.
        move |error| told.call_once(|| clarim_hub::log::write(&format!("microphone: {error:#}"))),
    )?;
    Ok((stream, rate, move || mic::microphone().and_then(|now| Ok(now.id()?)).is_ok_and(|now| now == chosen)))
}

#[cfg(feature = "lab")]
fn open(sound: Sender<Heard>) -> Result<((), u32, impl Fn() -> bool)> {
    std::thread::spawn(move || clarim_hub::room::lab::listen(|mono| drop(sound.send(Heard::Sound(Instant::now(), mono)))));
    Ok(((), RATE, || true))
}

/// Until the person turns it off or the microphone in use changes.
fn listen(app: &AppHandle) -> Result<()> {
    let (send, heard): (Sender<Heard>, Receiver<Heard>) = channel();
    let (_stream, rate, chosen) = open(send.clone())?;
    let mut clean = Clean::new(rate);
    let checks = checker(send);
    let mut wake = Wake::new(RATE)?;
    let (mut looked, mut alive) = (Instant::now(), Instant::now());
    let mut deaf = Some(Instant::now());
    let mut busy_until = Instant::now();
    let mut hush = Hush::default();
    let mut calls: VecDeque<Instant> = VecDeque::new();
    let greeting = Greeting { ready: Arc::default(), over: Arc::new(Mutex::new(Some(Instant::now()))) };
    greeting.prepare();
    loop {
        if looked.elapsed() > Duration::from_secs(1) {
            looked = Instant::now();
            if !settings::load().wake || crate::lock::locked() || !chosen() || alive.elapsed() > Duration::from_secs(5) {
                stop(app, &mut wake);
                return Ok(());
            }
        }
        let todo = match heard.recv_timeout(Duration::from_millis(200)) {
            Ok(Heard::Sound(at, mono)) => {
                alive = Instant::now();
                if mono.iter().any(|sample| *sample != 0.0) {
                    deaf = None;
                } else if deaf.is_some_and(|since| since.elapsed() > Duration::from_secs(5)) {
                    deaf = None;
                    tell_deaf(app);
                }
                // Whatever comes next, it cannot miss anything.
                let mono = clean.push(&mono)?;
                // A key held down comes first.
                if app.state::<Desk>().listening.load(Ordering::Relaxed) {
                    busy_until = alive + ECHO;
                }
                if at < busy_until {
                    stop(app, &mut wake);
                    continue;
                }
                // The agent is saying hello: that is not the request.
                if greeting.over.lock().is_none_or(|over| at < over) {
                    continue;
                }
                let answered = app.state::<Desk>().answered.lock().take();
                if let Some((id, since)) = answered
                    && since.elapsed() < Duration::from_secs(3)
                    && wake.who().is_none()
                {
                    wake.follow(id.clone());
                    app.state::<Desk>().tell(In::Follow(id));
                }
                if let Some(id) = wake.who() {
                    let _ = app.emit("level", json!({"id": id, "level": (mic::level(&mono) * 6.0).min(1.0)}));
                }
                wake.push(&mono)
            }
            // "Done, Odin." can be an agent speaking.
            Ok(Heard::Text { check, text }) => {
                let text = if echo(app, &text, check.began) { "" } else { &text };
                wake.checked(check.phrase, check.whole, text, &agents::load().unwrap_or_default())
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        let reading = app.state::<Desk>().spoke.lock().as_ref().is_some_and(|(over, _)| over.is_none());
        room::soften(hush.now(reading, wake.curious(), wake.who().is_some()));
        for step in todo {
            if let Do::Called { id, .. } | Do::Hear { id, again: true, .. } = &step {
                calls.push_back(Instant::now());
                while calls.front().is_some_and(|first| first.elapsed() > Duration::from_secs(60)) {
                    calls.pop_front();
                }
                if calls.len() > MOST_CALLS {
                    let id = id.clone();
                    stop(app, &mut wake);
                    settings::save(&settings::Settings { wake: false, ..settings::load() })?;
                    app.state::<Desk>().tell(In::Trouble(id, Say::TooManyCalls.text().into()));
                    let _ = app.emit("options", settings::load());
                    return Ok(());
                }
            }
            if let Do::Called { id, alone: true } = &step
                && wake.waiting()
            {
                greeting.say(id);
            }
            act(app, step, &checks);
        }
    }
}

/// The option is on, and nobody would ever be heard. Once is enough: a microphone that takes noise away can also be this
/// quiet.
fn tell_deaf(app: &AppHandle) {
    static TOLD: std::sync::Once = std::sync::Once::new();
    TOLD.call_once(|| {
        let why = mic::deaf();
        clarim_hub::log::write(&format!("calls: {why}"));
        if let Some(first) = agents::load().unwrap_or_default().first() {
            app.state::<Desk>().tell(In::Trouble(first.id.clone(), why.text().into()));
        }
    });
}

/// Whoever speaks over an agent is heard better when it speaks softer. With a television on, or people talking, it would
/// go up and down all the time: after two that called nobody, it stays as it is until it ends.
#[derive(Default)]
struct Hush {
    curious: bool,
    wrong: u32,
}

impl Hush {
    fn now(&mut self, reading: bool, curious: bool, called: bool) -> bool {
        if !reading {
            self.wrong = 0;
        } else if self.curious && !curious && !called {
            self.wrong += 1;
        }
        self.curious = reading && curious;
        self.curious && self.wrong < 2
    }
}

/// What was left of an agent's own voice, and not the person.
fn echo(app: &AppHandle, text: &str, began: Instant) -> bool {
    app.state::<Desk>().spoke.lock().as_ref().is_some_and(|(over, words)| match over {
        Some(over) if began >= *over => wake::echo(text, words, began - *over),
        _ => wake::parrot(text, words),
    })
}

/// One at a time, and only the last two phrases: with a television on, those before them would hold back a real call.
fn checker(send: Sender<Heard>) -> Sender<Check> {
    let (checks, asked) = channel::<Check>();
    std::thread::spawn(move || {
        while let Ok(first) = asked.recv() {
            let all: Vec<Check> = std::iter::once(first).chain(asked.try_iter()).collect();
            let newest = all.last().map_or(0, |check| check.phrase);
            for mut check in all.into_iter().filter(|check| check.phrase + 1 >= newest) {
                let text = engine::hear(&std::mem::take(&mut check.sound), RATE, true).unwrap_or_default();
                if send.send(Heard::Text { check, text }).is_err() {
                    return;
                }
            }
        }
    });
    checks
}

fn stop(app: &AppHandle, wake: &mut Wake) {
    if wake.reset().is_some() {
        app.state::<Desk>().tell(In::Deaf);
    }
}

fn act(app: &AppHandle, step: Do, checks: &Sender<Check>) {
    let app = app.clone();
    let began = |sound: &[f32]| Instant::now().checked_sub(Duration::from_secs_f32(sound.len() as f32 / RATE as f32)).unwrap_or_else(Instant::now);
    match step {
        Do::Check { phrase, whole, sound } => {
            let began = began(&sound);
            let _ = checks.send(Check { phrase, whole, sound, began });
        }
        Do::Called { id, .. } => app.state::<Desk>().tell(In::Called(id)),
        Do::Hear { id, sound, again } => {
            let began = began(&sound);
            std::thread::spawn(move || {
                let desk = app.state::<Desk>();
                let mut to = id.clone();
                let text = match engine::hear(&sound, RATE, false) {
                    Ok(text) if again && (echo(&app, &text, began) || wake::goodbye(&text)) => None,
                    Ok(text) => match wake::called(&text, &agents::load().unwrap_or_default()) {
                        // The person changed their mind and called someone else.
                        Some((other, rest)) if other != id => {
                            desk.tell(In::Called(other.clone()));
                            to = other;
                            Some(rest)
                        }
                        Some((_, rest)) => Some(rest),
                        None => Some(text),
                    },
                    Err(error) => {
                        desk.tell(In::Trouble(id, shown(&error)));
                        None
                    }
                };
                // Only silence after the call.
                desk.tell(In::Heard(to, text.filter(|text| !text.trim().is_empty())));
            });
        }
        Do::Ask { id, text } => {
            let desk = app.state::<Desk>();
            desk.tell(In::Called(id.clone()));
            desk.tell(In::Heard(id, Some(text)));
        }
        Do::GiveUp { id } => app.state::<Desk>().tell(In::Heard(id, None)),
    }
}

/// What an agent says when only its name was called: "Oi." in its own voice, made beforehand so it comes at once.
struct Greeting {
    ready: Arc<Mutex<HashMap<String, Audio>>>,
    /// Sound from before this moment has the greeting in it. `None` while it plays.
    over: Arc<Mutex<Option<Instant>>>,
}

impl Greeting {
    fn prepare(&self) {
        let ready = self.ready.clone();
        std::thread::spawn(move || {
            for agent in agents::load().unwrap_or_default() {
                if let Ok(audio) = voice::synthesize(if lang::code() == "pt" { "Oi." } else { "Yes?" }, &agent.voice) {
                    ready.lock().insert(agent.id, audio);
                }
            }
        });
    }

    fn say(&self, id: &str) {
        if std::env::var_os("CLARIM_MUTE").is_some() {
            return;
        }
        let hello = self.ready.lock().get(id).cloned().filter(|_| settings::load().aloud);
        // A word that comes back from the room would be the request. Two notes would not.
        let tail = if hello.is_some() { ECHO } else { Duration::from_millis(150) };
        let over = self.over.clone();
        *over.lock() = None;
        std::thread::spawn(move || {
            let _ = voice::play(&hello.unwrap_or_else(chime), 1.0, &Default::default());
            *over.lock() = Some(Instant::now() + tail);
        });
    }
}

/// Two short notes going up: "go ahead".
fn chime() -> Audio {
    let rate = 24_000;
    let samples = (0..rate / 5).map(|i| {
        let t = i as f32 / rate as f32;
        let (note, since) = if t < 0.08 { (660.0, t) } else { (880.0, t - 0.08) };
        (t * note * std::f32::consts::TAU).sin() * (-since * 22.0).exp() * (since * 400.0).min(1.0)
    });
    Audio { rate, samples: samples.collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_television_does_not_keep_the_agent_down() {
        let mut hush = Hush::default();
        assert!(!hush.now(false, true, false), "nobody is reading");
        for _ in 0..2 {
            assert!(hush.now(true, true, false) && hush.now(true, true, false));
            assert!(!hush.now(true, false, false));
        }
        assert!(!hush.now(true, true, false), "twice for nothing");
        hush.now(false, false, false);
        assert!(hush.now(true, true, false), "another voice");
        // Called: the next one is as good as new.
        assert!(!hush.now(true, false, true) && hush.now(true, true, false) && hush.wrong == 0);
    }
}
