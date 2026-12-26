//! The whole path without a microphone, a speaker or an AI: the real desk on a real port, two chats that delay, join,
//! repeat, fail and reload, and a person in a hurry.
use clarim_hub::conversation::{self, Stage, Tell};
use clarim_hub::floor::{Face, Id, In};
use clarim_hub::hub::Hub;
use clarim_hub::lang::Say;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TEAM: [&str; 6] = ["odin", "fernanda", "ana", "rui", "lia", "ivo"];

static SEED: AtomicU64 = AtomicU64::new(7);

fn roll(sides: u64) -> u64 {
    let x = SEED.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    ((x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB) >> 33) % sides
}

fn pause(most: u64) {
    std::thread::sleep(Duration::from_millis(roll(most)));
}

#[derive(Default)]
struct Seen {
    microphone: Option<Id>,
    speaker: Option<Id>,
    hushed: HashSet<Id>,
    words: HashMap<Id, (String, String)>,
    read: Vec<(String, String)>,
    faces: HashMap<String, Face>,
    sent: u32,
    wrong: Vec<String>,
}

/// A stage that writes down what it is asked to do, and whether it should have been.
#[derive(Clone, Default)]
struct Paper(Arc<Mutex<Seen>>);

impl Paper {
    fn later(&self, most: u64, tell: &Tell, event: In) {
        let tell = tell.clone();
        std::thread::spawn(move || {
            pause(most);
            let _ = tell.send(event);
        });
    }
}

impl Stage for Paper {
    fn locked(&self) -> bool {
        roll(30) == 0
    }

    fn listen(&mut self, turn: Id, _: &str, tell: &Tell) {
        let mut seen = self.0.lock().unwrap();
        if seen.microphone.is_some() || seen.speaker.is_some() {
            seen.wrong.push(format!("turn {turn} listens over something"));
        }
        seen.microphone = Some(turn);
        self.later(20, tell, In::Voice(turn));
    }

    fn take(&mut self, turn: Id, tell: &Tell) {
        let mut seen = self.0.lock().unwrap();
        assert_eq!(seen.microphone.take(), Some(turn));
        let text = match roll(10) {
            0 => Ok(None),
            1 => Err("the transcription failed".into()),
            _ => {
                seen.sent += 1;
                Ok(Some(format!("said {turn}.")))
            }
        };
        self.later(60, tell, In::Text(turn, text));
    }

    fn forget(&mut self, turn: Id) {
        assert_eq!(self.0.lock().unwrap().microphone.take(), Some(turn));
    }

    fn prepare(&mut self, reading: Id, agent: &str, words: &str, tell: &Tell) {
        let mut seen = self.0.lock().unwrap();
        let words = (agent.to_owned(), words.to_owned());
        // Cut at its beginning, and now it begins again.
        if seen.words.iter().any(|(id, other)| *other == words && seen.hushed.contains(id)) {
            seen.read.retain(|other| *other != words);
        }
        seen.words.insert(reading, words);
        self.later(80, tell, if roll(15) == 0 { In::Read(reading, Err("no voice".into())) } else { In::Ready(reading) });
    }

    fn play(&mut self, reading: Id, tell: &Tell) {
        let mut seen = self.0.lock().unwrap();
        if seen.microphone.is_some() || seen.speaker.is_some() || seen.hushed.contains(&reading) {
            seen.wrong.push(format!("reading {reading} speaks over something"));
        }
        seen.speaker = Some(reading);
        let words = seen.words[&reading].clone();
        // Two failures are told with the same words.
        if words.1 != Say::AgentFailed.text() && seen.read.contains(&words) {
            seen.wrong.push(format!("{words:?} was read twice"));
        }
        seen.read.push(words);
        let (paper, tell) = (self.clone(), tell.clone());
        std::thread::spawn(move || {
            pause(300);
            paper.0.lock().unwrap().speaker.take_if(|now| *now == reading);
            let _ = tell.send(In::Read(reading, Ok(())));
        });
    }

    fn hush(&mut self, reading: Id) {
        let mut seen = self.0.lock().unwrap();
        seen.hushed.insert(reading);
        seen.speaker.take_if(|now| *now == reading);
    }

    fn show(&mut self, agent: &str, face: &Face) {
        self.0.lock().unwrap().faces.insert(agent.into(), face.clone());
    }
}

/// As the mod in a Claude chat: takes messages while it is busy, and may answer several with the same words.
fn chat(session: &'static str, door: Arc<(String, String)>, over: Arc<AtomicBool>) {
    let post = move |path: &str, body: Value| -> Option<Value> {
        let mut reply = ureq::post(format!("{}/claude/{path}", door.0)).header("x-clarim-token", &door.1).send_json(body).ok()?;
        reply.body_mut().read_json().ok()
    };
    let holding: Arc<Mutex<Vec<Value>>> = Arc::default();
    let ids = |holding: &Mutex<Vec<Value>>| holding.lock().unwrap().iter().map(|m| m["id"].clone()).collect::<Vec<_>>();
    let (hands, say) = (holding.clone(), post.clone());
    let done = over.clone();
    std::thread::spawn(move || {
        let mut answer = 0;
        while !done.load(Ordering::Relaxed) {
            pause(250);
            let count = 1 + roll(3) as usize;
            let taken: Vec<Value> = hands.lock().unwrap().iter().take(count).cloned().collect();
            if taken.is_empty() {
                continue;
            }
            answer += 1;
            for message in &taken {
                say("say", json!({"id": message["id"], "state": "began"}));
            }
            pause(400);
            if roll(2) == 0 {
                // An older mod tells the first words to every message, and twice.
                for message in taken.iter().chain(&taken) {
                    say("say", json!({"id": message["id"], "text": format!("{session} first {answer}.")}));
                }
                pause(200);
            }
            let error = (roll(12) == 0).then_some("the turn failed");
            for message in &taken {
                hands.lock().unwrap().retain(|other| other["id"] != message["id"]);
                say("answer", json!({"id": message["id"], "text": format!("{session} answer {answer}."), "error": error}));
                say("answer", json!({"id": message["id"], "text": format!("{session} again {answer}."), "error": error}));
            }
        }
    });
    while !over.load(Ordering::Relaxed) {
        let Some(message) = post("next", json!({"session": session, "holding": ids(&holding)})) else { continue };
        match roll(8) {
            // Lost on the way: the chat reloaded as it came.
            0 => {}
            _ => {
                assert!(!ids(&holding).contains(&message["id"]), "handed over twice");
                post("say", json!({"id": message["id"], "state": "queued"}));
                holding.lock().unwrap().push(message);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_overlaps_repeats_or_hangs() {
    let home = std::env::temp_dir().join(format!("clarim-confused-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: nothing else runs yet in this process.
    unsafe { std::env::set_var("CLARIM_HOME", &home) };
    let agent = |id: &str| json!({"id": id, "name": id, "app": "claude", "session": id});
    std::fs::write(home.join("agents.json"), json!(TEAM.map(agent)).to_string()).unwrap();

    let hub = Hub::default();
    tokio::spawn(hub.clone().serve());
    let door = loop {
        tokio::time::sleep(Duration::from_millis(20)).await;
        if let Some(door) = std::fs::read(home.join("hub.json")).ok().and_then(|raw| serde_json::from_slice::<Value>(&raw).ok()) {
            break Arc::new((format!("http://127.0.0.1:{}", door["port"]), door["token"].as_str().unwrap().to_owned()));
        }
    };
    let over = Arc::<AtomicBool>::default();
    for session in TEAM {
        let (door, over) = (door.clone(), over.clone());
        std::thread::spawn(move || chat(session, door, over));
    }
    tokio::time::sleep(Duration::from_millis(300)).await;

    let paper = Paper::default();
    let (tell, told) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(conversation::run(hub, paper.clone(), tell.clone(), told, Arc::default()));
    let rounds = std::env::var("ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(60);
    for _ in 0..rounds {
        tell.send(In::Press(TEAM[roll(TEAM.len() as u64) as usize].into())).unwrap();
        // Held, or two taps.
        tokio::time::sleep(Duration::from_millis(if roll(2) == 0 { 310 + roll(100) } else { roll(80) })).await;
        tell.send(In::Lift).unwrap();
        tokio::time::sleep(Duration::from_millis(roll(500))).await;
    }
    let mut quiet = 0;
    for _ in 0..400 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let calm = paper.0.lock().unwrap().faces.values().all(|face| *face == Face::Idle);
        quiet = if calm { quiet + 1 } else { 0 };
        if quiet == 10 {
            break;
        }
    }
    over.store(true, Ordering::Relaxed);
    let _ = std::fs::remove_dir_all(&home);
    let seen = paper.0.lock().unwrap();
    println!("{} messages, {} answers read, {} silenced", seen.sent, seen.read.len(), seen.hushed.len());
    assert!(seen.wrong.is_empty(), "{:#?}", seen.wrong);
    assert_eq!(quiet, 10, "someone is still waiting: {:?}", seen.faces);
    assert!(seen.sent > 10 && seen.read.len() > 5);
}
