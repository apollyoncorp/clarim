#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod calls;
mod keys;
mod lid;
mod lock;
mod mic;

use anyhow::{Context, Result};
use base64::Engine;
use clarim_hub::conversation::{self, Stage, Tell};
use clarim_hub::floor::{Face, Id, In};
use clarim_hub::lang::{self, Say, shown};
use clarim_hub::settings::{self, Settings};
use clarim_hub::voice::{self, Speaker, Speech};
use clarim_hub::{agents, engine, hub::Hub, vad};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tokio::sync::broadcast::error::RecvError;

struct Desk {
    hub: Hub,
    tell: Tell,
    /// The key or the face keeps the microphone open.
    listening: Arc<AtomicBool>,
    /// The last voice that was read aloud: when it ended, or `None` while it goes on, and its words.
    spoke: Mutex<Option<(Option<Instant>, String)>>,
    /// Who has just finished answering, and when: the person may go on without calling it again.
    answered: Mutex<Option<(String, Instant)>>,
    /// The size the screen asked for.
    size: Mutex<Option<(f64, f64)>>,
}

impl Desk {
    fn tell(&self, event: In) {
        let _ = self.tell.send(event);
    }
}

struct Reading {
    agent: String,
    words: String,
    /// `None` until the voice is made, and for good when the person reads it instead.
    speech: Option<Arc<Speech>>,
    stop: Arc<AtomicBool>,
}

/// One part of a speech, for the screen: all the words, and which of them are heard now.
fn talk(words: &str, speech: &Speech, index: usize, audio: &voice::Audio) -> Value {
    let (from, to) = speech.words(index);
    json!({"state": "talk", "text": words, "seconds": audio.seconds(), "levels": audio.levels(), "from": from, "to": to})
}

/// Work on a thread of its own. Should it break, the floor is told, and does not wait for an end that never comes.
fn apart(tell: &Tell, broke: In, work: impl FnOnce() + Send + 'static) {
    let tell = tell.clone();
    std::thread::spawn(move || {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err() {
            let _ = tell.send(broke);
        }
    });
}

fn open_engines() {
    std::thread::spawn(|| {
        if let Err(error) = engine::open_ear() {
            clarim_hub::log::write(&format!("speech model: {error:#}"));
        }
    });
    if settings::load().aloud {
        std::thread::spawn(voice::warm);
    }
}

/// The real microphone, speaker and screen.
struct Window {
    app: AppHandle,
    recording: Option<mic::Recording>,
    readings: Arc<Mutex<HashMap<Id, Reading>>>,
    /// The last one that was cut, which may begin again in a moment.
    cut: Option<Reading>,
}

impl Stage for Window {
    fn listen(&mut self, turn: Id, agent: &str, tell: &Tell) {
        // They may have been closed for lack of use, and open while the person speaks.
        open_engines();
        let (screen, who, heard, failed) = (self.app.clone(), agent.to_owned(), tell.clone(), tell.clone());
        let on_level = move |level: f32| {
            let _ = screen.emit("level", json!({"id": who, "level": (level * 6.0).min(1.0)}));
        };
        self.recording =
            Some(mic::start(on_level, move || drop(heard.send(In::Voice(turn))), move |error| drop(failed.send(In::Text(turn, Err(shown(error)))))));
    }

    fn take(&mut self, turn: Id, tell: &Tell) {
        let Some(recording) = self.recording.take() else { return };
        let done = tell.clone();
        apart(tell, In::Text(turn, Err(Say::Broke.text().into())), move || {
            let text = recording.finish().and_then(|voice| voice.map(|sound| engine::hear(&sound, vad::RATE, false)).transpose());
            let _ = done.send(In::Text(turn, text.map_err(|error| shown(&error))));
        });
    }

    fn forget(&mut self, _: Id) {
        if let Some(recording) = self.recording.take() {
            recording.cancel();
        }
    }

    fn prepare(&mut self, reading: Id, agent: &str, words: &str, tell: &Tell) {
        let same = self.cut.take().filter(|cut| cut.agent == agent && cut.words == words);
        let speech = same.and_then(|cut| cut.speech).filter(|speech| speech.whole() && settings::load().aloud);
        let (made, stop) = (speech.is_some(), Arc::<AtomicBool>::default());
        let new = Reading { agent: agent.to_owned(), words: words.to_owned(), speech, stop: stop.clone() };
        self.readings.lock().insert(reading, new);
        if made {
            let _ = tell.send(In::Ready(reading));
            return;
        }
        let (readings, agent, words, done) = (self.readings.clone(), agent.to_owned(), words.to_owned(), tell.clone());
        apart(tell, In::Read(reading, Err(Say::Broke.text().into())), move || {
            let made = || -> Result<Option<Arc<Speech>>> {
                if !settings::load().aloud || lock::locked() {
                    return Ok(None);
                }
                let voice = agents::load()?.into_iter().find(|a| a.id == agent).context("the agent was removed")?.voice;
                Ok(Some(Speech::begin(&words, &voice, &stop)?))
            };
            // Without a voice, the words are shown for the person to read.
            let speech = made().unwrap_or_else(|error| {
                shown(&error);
                None
            });
            let mut readings = readings.lock();
            // Silenced while the voice was being made: there is nothing to keep.
            let Some(waiting) = readings.get_mut(&reading) else { return };
            waiting.speech = speech;
            let _ = done.send(In::Ready(reading));
        });
    }

    fn play(&mut self, id: Id, tell: &Tell) {
        let (readings, done, app) = (self.readings.clone(), tell.clone(), self.app.clone());
        let Some((agent, speech, stop, words)) = readings.lock().get(&id).map(|r| (r.agent.clone(), r.speech.clone(), r.stop.clone(), r.words.clone())) else {
            let _ = tell.send(In::Read(id, Ok(())));
            return;
        };
        apart(tell, In::Read(id, Err(Say::Broke.text().into())), move || {
            // Locked since the voice was made.
            let played = match speech.filter(|_| !lock::locked()) {
                Some(speech) => {
                    let volume = if std::env::var_os("CLARIM_MUTE").is_some() { 0.0 } else { 1.0 };
                    let desk = app.state::<Desk>();
                    *desk.spoke.lock() = Some((None, words.clone()));
                    let mut speaker = Speaker::default();
                    let mut played = Ok(());
                    for index in 0..speech.parts.len() {
                        let Some(audio) = speech.part(index, &stop) else {
                            // The person is told that there is more, or it would seem to end there.
                            if !stop.load(Ordering::Relaxed) {
                                played = Err(Say::RestInChat.into());
                            }
                            break;
                        };
                        // The first one was shown when its turn came.
                        if index > 0 {
                            let mut event = talk(&words, &speech, index, &audio);
                            event["id"] = agent.as_str().into();
                            // Under the lock, so that it is never shown after the end of a reading that was cut.
                            let readings = readings.lock();
                            if readings.contains_key(&id) {
                                let _ = app.emit("state", event);
                            }
                        }
                        played = speaker.play(&audio, index + 1 == speech.parts.len(), volume, &stop);
                        if played.is_err() {
                            break;
                        }
                    }
                    *desk.spoke.lock() = Some((Some(Instant::now()), words));
                    played
                }
                None => {
                    let count = words.split_whitespace().count();
                    // Read by the person instead: it stays on screen for as long as reading takes.
                    let until = Instant::now() + Duration::from_secs(3) + count as u32 * Duration::from_millis(280);
                    while Instant::now() < until && !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Ok(())
                }
            };
            readings.lock().remove(&id);
            let _ = done.send(In::Read(id, played.map_err(|error| shown(&error))));
        });
    }

    fn hush(&mut self, id: Id) {
        if let Some(reading) = self.readings.lock().remove(&id) {
            reading.stop.store(true, Ordering::Relaxed);
            self.cut = Some(reading);
        }
    }

    fn over(&mut self, agent: &str, _words: &str) {
        *self.app.state::<Desk>().answered.lock() = Some((agent.to_owned(), Instant::now()));
    }

    fn show(&mut self, agent: &str, face: &Face) {
        let event = match face {
            Face::Idle => json!({"state": "idle"}),
            Face::You => json!({"state": "you"}),
            Face::Think(text) => json!({"state": "think", "text": text}),
            Face::Queue(text) => json!({"state": "queue", "text": text}),
            Face::Waits(text) => json!({"state": "blocked", "text": text}),
            Face::Error(text) => json!({"state": "error", "text": text}),
            Face::Talk(id) => {
                let readings = self.readings.lock();
                let Some(reading) = readings.get(id) else { return };
                debug_assert_eq!(reading.agent, agent);
                match reading.speech.as_ref().and_then(|speech| Some((speech, speech.part(0, &AtomicBool::new(false))?))) {
                    Some((speech, audio)) => talk(&reading.words, speech, 0, &audio),
                    None => json!({"state": "talk", "text": reading.words, "seconds": 0.0, "levels": []}),
                }
            }
        };
        let mut event = event;
        event["id"] = agent.into();
        let more = match face {
            Face::Talk(_) => format!(" {:.1} s", event["seconds"].as_f64().unwrap_or_default()),
            Face::Error(error) => format!(": {error}"),
            _ => String::new(),
        };
        clarim_hub::log::write(&format!("{agent} {}{more}", event["state"].as_str().unwrap_or_default()));
        if std::env::var_os("CLARIM_TRY").is_some() {
            eprintln!(
                "{:.1} {agent} {} {}",
                std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs_f64() % 1000.0,
                event["state"],
                event["text"]
            );
        }
        let _ = self.app.emit("state", event);
    }

    fn locked(&self) -> bool {
        lock::locked()
    }
}

#[tauri::command]
fn list() -> Result<Vec<Value>, String> {
    let photo = |id: &str| {
        let bytes = std::fs::read(agents::home().join(format!("photos/{id}.jpg"))).ok()?;
        Some(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
    };
    let list = agents::load().map_err(|e| format!("{e:#}"))?;
    Ok(list
        .iter()
        .map(|a| json!({"id": a.id, "name": a.name, "app": a.app, "color": a.color, "chat": a.app == agents::App::Claude, "photo": photo(&a.id)}))
        .collect())
}

#[tauri::command]
fn press(desk: State<Desk>, id: String) {
    desk.tell(In::Press(id));
}

#[tauri::command]
fn lift(desk: State<Desk>) {
    desk.tell(In::Lift);
}

#[tauri::command]
fn options() -> Settings {
    // The screen needs to know the language in use, chosen or not.
    Settings { language: Some(lang::code()), ..settings::load() }
}

#[tauri::command]
fn choose(desk: State<Desk>, options: Settings) -> Result<(), String> {
    // The language, the keys and the words are chosen in the file, and the screen does not write them.
    let saved = settings::load();
    let changed = saved.aloud != options.aloud;
    settings::save(&Settings { language: saved.language, keys: saved.keys, words: saved.words, ..options }).map_err(|e| e.to_string())?;
    if changed {
        open_engines();
        desk.tell(In::Aloud);
    }
    Ok(())
}

/// Starts a program without waiting for it here. Its end is still taken, or it would stay in the list of processes.
fn leave(command: &mut std::process::Command) -> Result<()> {
    let mut program = command.spawn()?;
    std::thread::spawn(move || program.wait());
    Ok(())
}

/// Brings up the chat of an agent, in the app it lives in.
#[tauri::command]
fn open_chat(desk: State<Desk>, id: String) -> Result<(), String> {
    let open = || -> Result<()> {
        let agent = agents::load()?.into_iter().find(|a| a.id == id).context("the agent was removed")?;
        // A chat in a terminal: its program comes to the front.
        let bundle = |app: &String| app.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c)) && !app.starts_with('-');
        if let Some(app) = desk.hub.terminal(&agent.session).filter(bundle)
            && cfg!(target_os = "macos")
        {
            return leave(std::process::Command::new("/usr/bin/open").args(["-b", &app]));
        }
        let link = agent.link().context("this app has no link to a chat")?;
        let mut command = if cfg!(target_os = "macos") {
            std::process::Command::new("/usr/bin/open")
        } else if cfg!(windows) {
            let mut start = std::process::Command::new("rundll32");
            start.arg("url.dll,FileProtocolHandler");
            start
        } else {
            std::process::Command::new("xdg-open")
        };
        leave(command.arg(link))
    };
    open().map_err(|e| e.to_string())
}

/// An agent can enter or leave while Clarim is open. Its face and its key come and go with it.
fn watch(app: &tauri::AppHandle, trial: bool, best: &str) {
    let keys = settings::load().keys;
    // A trial takes keys only when it has its own.
    let trial = trial && keys.is_none();
    let keys = keys.unwrap_or_else(|| best.into());
    let (mut known, mut broken) = (None, false);
    let mut held = 0;
    let mut faults: Vec<String> = Vec::new();
    loop {
        // A list that cannot be read now is read again in a while.
        if let Ok(list) = agents::load() {
            let photo = |id: &str| std::fs::metadata(agents::home().join(format!("photos/{id}.jpg"))).and_then(|file| file.modified()).ok();
            let list: Vec<_> = list.into_iter().map(|a| (photo(&a.id), a.id, a.name, a.color, a.app)).collect();
            let wanted = if trial { 0 } else { list.len().min(9) };
            // Told on the next round: when Clarim opens, the faces are not there yet.
            for agent in faults.drain(..) {
                app.state::<Desk>().tell(In::Fault(agent, Say::KeyTaken.text().into()));
            }
            for index in held..wanted {
                let taken = app.global_shortcut().on_shortcut(format!("{keys}+Digit{}", index + 1).as_str(), move |app, _, event| match event.state() {
                    ShortcutState::Pressed if lock::locked() => {}
                    ShortcutState::Pressed => {
                        if let Some(agent) = agents::load().ok().and_then(|list| list.into_iter().nth(index)) {
                            app.state::<Desk>().tell(In::Press(agent.id));
                        }
                    }
                    ShortcutState::Released => app.state::<Desk>().tell(In::Lift),
                });
                if let Err(error) = taken {
                    clarim_hub::log::write(&format!("shortcut {}: {error}", index + 1));
                    faults.push(list[index].1.clone());
                }
            }
            for index in wanted..held {
                let _ = app.global_shortcut().unregister(format!("{keys}+Digit{}", index + 1).as_str());
            }
            held = wanted;
            if broken || known.as_ref().is_some_and(|known| *known != list) {
                let _ = app.emit("agents", ());
            }
            (known, broken) = (Some(list), false);
        } else {
            broken = true;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// The window is only as large as what it shows, so it never covers what is behind it. Its right edge stays put.
#[tauri::command]
fn fit(window: tauri::WebviewWindow, desk: State<Desk>, width: f64, height: f64) -> Result<(), String> {
    *desk.size.lock() = Some((width, height));
    place(&window, width, height)
}

/// A monitor that comes or goes would leave the faces out of sight or in the middle of the screen.
fn follow(window: &tauri::WebviewWindow) {
    let mut before = main_screen(window);
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let now = main_screen(window);
        if now == before {
            continue;
        }
        before = now;
        // The menu bar and the Dock take a moment to arrive at the new screen.
        std::thread::sleep(Duration::from_secs(1));
        let size = *window.state::<Desk>().size.lock();
        if let Some((width, height)) = size {
            let _ = place(window, width, height);
        }
    }
}

/// Which screen it is, where, and how large.
#[cfg(target_os = "macos")]
fn main_screen(_: &tauri::WebviewWindow) -> [f64; 5] {
    use objc2_core_graphics::{CGDisplayBounds, CGMainDisplayID};
    let id = CGMainDisplayID();
    let area = CGDisplayBounds(id);
    [f64::from(id), area.origin.x, area.origin.y, area.size.width, area.size.height]
}

#[cfg(not(target_os = "macos"))]
fn main_screen(window: &tauri::WebviewWindow) -> [f64; 5] {
    let screen = window.primary_monitor().ok().flatten();
    screen.map_or([0.0; 5], |screen| {
        let area = screen.work_area();
        [screen.scale_factor(), area.position.x.into(), area.position.y.into(), area.size.width.into(), area.size.height.into()]
    })
}

fn place(window: &tauri::WebviewWindow, width: f64, height: f64) -> Result<(), String> {
    let place = || -> tauri::Result<()> {
        let Some(screen) = window.primary_monitor()? else { return Ok(()) };
        let (scale, area) = (screen.scale_factor(), screen.work_area());
        // macOS places windows in points, the same across screens. Windows does it in the pixels of each screen.
        let unit = if cfg!(target_os = "macos") { 1.0 } else { scale };
        let (width, height) = (width * unit, height * unit);
        let x = (area.position.x as f64 + area.size.width as f64) / scale * unit - width;
        let y = (area.position.y as f64 + area.size.height as f64 / 2.0) / scale * unit - height / 2.0;
        if cfg!(target_os = "macos") {
            window.set_size(LogicalSize::new(width, height))?;
            window.set_position(LogicalPosition::new(x, y))
        } else {
            window.set_size(PhysicalSize::new(width, height))?;
            window.set_position(PhysicalPosition::new(x, y))
        }
    };
    place().map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
mod mac {
    use tauri_nspanel::{CollectionBehavior, PanelLevel, StyleMask, WebviewWindowExt, tauri_panel};

    tauri_panel! {
        panel!(DockPanel { config: { can_become_key_window: false, is_floating_panel: true } })
    }

    /// Above every window and every space, full screen included, and a click on it leaves the focus where it was.
    pub fn float(window: &tauri::WebviewWindow) -> tauri::Result<()> {
        let panel = window.to_panel::<DockPanel>()?;
        panel.set_level(PanelLevel::Floating.value());
        panel.add_style_mask(StyleMask::empty().nonactivating_panel().into()).expect("a panel takes this style");
        panel.set_collection_behavior(CollectionBehavior::new().full_screen_auxiliary().can_join_all_spaces().into());
        panel.set_hides_on_deactivate(false);
        panel.show();
        Ok(())
    }
}

fn main() {
    engine::start();
    clarim_hub::log::breaks();
    let app = tauri::Builder::default().plugin(tauri_plugin_global_shortcut::Builder::new().build());
    // A trial may run beside the Clarim in use, and leaves the person's keys to it.
    let trial = std::env::var_os("CLARIM_TRY").is_some();
    let app = if trial { app } else { app.plugin(tauri_plugin_single_instance::init(|_, _, _| {})) };
    #[cfg(target_os = "macos")]
    let app = app.plugin(tauri_nspanel::init()).activate_ignoring_other_apps(false);
    let (tell, told) = tokio::sync::mpsc::unbounded_channel();
    let desk = Desk {
        hub: Hub::default(),
        tell: tell.clone(),
        listening: Arc::default(),
        spoke: Mutex::default(),
        answered: Mutex::default(),
        size: Mutex::default(),
    };
    let (hub, listening) = (desk.hub.clone(), desk.listening.clone());
    app.manage(desk)
        .invoke_handler(tauri::generate_handler![list, press, lift, fit, options, choose, open_chat])
        .setup(move |app| {
            let window = Window { app: app.handle().clone(), recording: None, readings: Arc::default(), cut: None };
            tauri::async_runtime::spawn(conversation::run(hub.clone(), window, tell, told, listening));
            let (screen, mut events) = (app.handle().clone(), hub.events());
            tauri::async_runtime::spawn(async move {
                loop {
                    match events.recv().await {
                        Ok(event) => drop(screen.emit("between", event)),
                        // Too many at once: the oldest ones are not shown.
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => break,
                    }
                }
            });
            tauri::async_runtime::spawn(async move {
                // With the disk full it does not open, and there may be room later.
                while let Err(error) = hub.clone().serve().await {
                    clarim_hub::log::write(&format!("the door closed: {error:#}"));
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            });
            open_engines();
            if !trial || cfg!(feature = "lab") {
                let listener = app.handle().clone();
                std::thread::spawn(move || calls::run(&listener));
            }

            let faces = app.handle().clone();
            let best = keys::best();
            std::thread::spawn(move || watch(&faces, trial, best));

            let window = app.get_webview_window("dock").context("no dock window")?;
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            // A mute trial is also out of sight.
            if !(trial && std::env::var_os("CLARIM_MUTE").is_some()) {
                #[cfg(target_os = "macos")]
                mac::float(&window)?;
                #[cfg(not(target_os = "macos"))]
                window.show()?;
            }

            std::thread::spawn(move || follow(&window));

            // A turn from a recording instead of the microphone, to test the whole path: CLARIM_TRY=agent:file.wav.
            // Several, with commas, are said one second apart.
            let trials = std::env::var("CLARIM_TRY").unwrap_or_default();
            let trials = trials.split(',').filter_map(|one| one.split_once(':').map(|(a, b)| (a.to_owned(), b.to_owned())));
            for (index, (id, wav)) in trials.enumerate() {
                let app = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(6 + index as u64)).await;
                    let text = tauri::async_runtime::spawn_blocking(move || {
                        let mut reader = hound::WavReader::open(wav)?;
                        let sound: Vec<f32> = reader.samples::<i16>().map(|s| s.map(|s| f32::from(s) / 32768.0)).collect::<Result<_, _>>()?;
                        engine::hear(&sound, reader.spec().sample_rate, false)
                    });
                    let desk = app.state::<Desk>();
                    match text.await.expect("the trial broke") {
                        Ok(text) => {
                            desk.tell(In::Called(id.clone()));
                            desk.tell(In::Heard(id, Some(text)));
                        }
                        Err(error) => desk.tell(In::Trouble(id, shown(&error))),
                    }
                });
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Clarim could not start")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                app.state::<Desk>().hub.close();
                engine::close();
            }
        });
}
