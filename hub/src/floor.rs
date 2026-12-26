//! Who has the floor: the one place that decides who is heard, who is read aloud and what each face shows.
//!
//! Nothing here touches a microphone, a speaker or a chat. Everything that happens enters as an `In`, one at a time,
//! and what must be done leaves as `Do`. Each thing said and each thing read has a number, so what arrives late, twice
//! or out of order is recognized and dropped.
use crate::lang::Say;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::Duration;

pub type Id = u64;

/// Shorter than this is a tap: it goes on listening until the next one.
const TAP: Duration = Duration::from_millis(300);
/// After a tap, this much silence closes the microphone: what was said is sent, and a tap by accident is forgotten.
const NOBODY_SPOKE: Duration = Duration::from_secs(10);
const LONGEST: Duration = Duration::from_secs(5 * 60);
const ERROR_STAYS: Duration = Duration::from_secs(7);
/// Pieces of 32 ms with a voice in them that make someone speaking.
const VOICE: u32 = 8;
/// When no voice was made for this long, none is coming: the words are shown for the person to read.
const NO_VOICE: Duration = Duration::from_secs(30);
/// The same for what was said, which may be five minutes long on a slow computer.
const NO_TEXT: Duration = Duration::from_secs(180);
/// An answer cut before this much of it, by the person turning to someone else, was not heard.
const HEARD: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq)]
pub enum In {
    /// The key or the face of an agent went down.
    Press(String),
    Lift,
    /// The open microphone caught a piece of a voice.
    Voice(Id),
    /// What was said in a turn. `None` when there was no voice in it.
    Text(Id, Result<Option<String>, String>),
    /// Someone was called by name. The microphone that heard it stays open.
    Called(String),
    /// An answer ended, and the person may go on without calling. It does not cut what is still to be read.
    Follow(String),
    /// Something went wrong with an agent, outside of any turn.
    Trouble(String, String),
    /// What was said to this agent after the call. `None` when nothing was.
    Heard(String, Option<String>),
    /// The open microphone closed.
    Deaf,
    /// Whether the chat has it and is still busy with something else.
    Queued(Id, bool),
    /// What an agent says before its answer is over.
    Early(Id, String),
    /// The chat stopped until the person answers it there. Said each time, even with the same words.
    Waits(Id, String),
    Answer(Id, Result<String, String>),
    /// What an agent found out by itself after it had answered, when the work it left running ended.
    News(String, String),
    /// It stopped until the person answers it, in the middle of something another agent asked. `None` when it goes on.
    Stuck(String, Option<String>),
    /// Something of this agent does not work, and nobody was talking to it.
    Fault(String, String),
    /// The voice for a reading was made.
    Ready(Id),
    /// The reading ended: by itself, stopped, or with an error.
    Read(Id, Result<(), String>),
    /// The person turned the voices on or off.
    Aloud,
    /// The computer was locked. Whoever is heard from now on may be somebody else.
    Locked,
    Tick,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    /// Opens the microphone.
    Listen {
        turn: Id,
        agent: String,
    },
    /// Closes it and turns what it heard into text.
    Take(Id),
    /// Closes it and forgets what it heard.
    Forget(Id),
    Send {
        turn: Id,
        agent: String,
        text: String,
    },
    /// Makes the voice, without playing it.
    Prepare {
        reading: Id,
        agent: String,
        words: String,
    },
    Play(Id),
    /// Stops the reading if it began, and throws it away.
    Hush(Id),
    /// The agent finished answering, with these words, and nothing else is going on with it: the person may go on.
    Over {
        agent: String,
        words: String,
    },
    Show {
        agent: String,
        face: Face,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Face {
    Idle,
    You,
    /// With what the person said, once it is known.
    Think(Option<String>),
    /// The chat is busy with something else, and takes it afterwards.
    Queue(Option<String>),
    /// The chat stopped, with what it says about it, until the person answers there.
    Waits(String),
    Talk(Id),
    Error(String),
}

struct Ear {
    turn: Id,
    agent: String,
    since: Duration,
    tapped: bool,
    voice: u32,
    last_voice: Duration,
    /// Opened by a call by name, so the microphone is not ours to open or close.
    called: bool,
}

struct Turn {
    agent: String,
    since: Duration,
    text: Option<String>,
    queued: bool,
    waits: Option<String>,
    /// What was already given to be read.
    said: Vec<String>,
}

struct Reading {
    id: Id,
    turn: Id,
    agent: String,
    words: String,
    /// When its voice was asked for, and then when it began to be read.
    since: Duration,
    ready: bool,
}

/// A turn that ended: what was read of it, and the last number in use when it did.
struct Ended {
    agent: String,
    at: Id,
    said: Vec<String>,
}

#[derive(Default)]
pub struct Floor {
    last: Id,
    ear: Option<Ear>,
    turns: BTreeMap<Id, Turn>,
    line: VecDeque<Reading>,
    playing: Option<Id>,
    /// When the last voice was made. On a busy computer, many asked for at once take their time.
    made: Duration,
    ended: VecDeque<Ended>,
    errors: HashMap<String, (Duration, String)>,
    stuck: HashMap<String, String>,
    faces: BTreeMap<String, Face>,
}

impl Floor {
    fn number(&mut self) -> Id {
        self.last += 1;
        self.last
    }

    /// The microphone was opened by the key or the face.
    pub fn listening(&self) -> bool {
        self.ear.as_ref().is_some_and(|ear| !ear.called)
    }

    /// Something is being heard or read.
    pub fn busy(&self) -> bool {
        self.ear.is_some() || !self.line.is_empty()
    }

    pub fn step(&mut self, now: Duration, event: In) -> Vec<Do> {
        let mut out = Vec::new();
        match event {
            In::Press(agent) => self.press(now, agent, &mut out),
            In::Lift => match &mut self.ear {
                Some(ear) if ear.called || ear.tapped => {}
                Some(ear) if now - ear.since < TAP => ear.tapped = true,
                Some(_) => self.take(now, &mut out),
                None => {}
            },
            In::Voice(turn) => {
                if let Some(ear) = self.ear.as_mut().filter(|ear| ear.turn == turn) {
                    ear.voice += 1;
                    ear.last_voice = now;
                }
            }
            In::Text(turn, text) => {
                // The microphone failed before it was closed.
                if let Some(ear) = self.ear.take_if(|ear| ear.turn == turn && !ear.called) {
                    self.turns.insert(turn, Turn { agent: ear.agent, since: now, text: None, queued: false, waits: None, said: Vec::new() });
                }
                self.text(now, turn, text, &mut out);
            }
            In::Called(agent) => {
                if self.ear.as_ref().is_none_or(|ear| ear.called) {
                    self.quiet(now, &agent, &mut out);
                    self.open(now, agent, true);
                }
            }
            In::Follow(agent) => {
                if self.ear.is_none() && self.line.is_empty() {
                    self.open(now, agent, true);
                }
            }
            In::Trouble(agent, error) => {
                self.errors.insert(agent, (now + ERROR_STAYS, error));
            }
            In::Heard(agent, text) => {
                let ear = self.ear.take_if(|ear| ear.called && ear.agent == agent);
                if let Some(text) = text {
                    // The person did something else while this was turned into text: it still goes to the one it was
                    // said to.
                    let turn = ear.map_or_else(|| self.number(), |ear| ear.turn);
                    self.turns.insert(turn, Turn { agent, since: now, text: None, queued: false, waits: None, said: Vec::new() });
                    self.text(now, turn, Ok(Some(text)), &mut out);
                }
            }
            In::Deaf => drop(self.ear.take_if(|ear| ear.called)),
            In::Queued(turn, queued) => {
                if let Some(turn) = self.turns.get_mut(&turn) {
                    turn.queued = queued;
                    turn.waits = None;
                }
            }
            In::Early(turn, words) => self.say(now, turn, words, &mut out),
            In::Waits(turn, words) => {
                if let Some(turn) = self.turns.get_mut(&turn) {
                    turn.waits = Some(words.clone());
                }
                self.turns.values_mut().for_each(|turn| turn.said.retain(|said| *said != words));
                self.say(now, turn, words, &mut out);
            }
            In::Answer(turn, answer) => {
                if self.turns.contains_key(&turn) {
                    match answer {
                        Ok(words) => self.say(now, turn, words, &mut out),
                        Err(error) => {
                            // The person may be far from the screen. Whoever stopped it in the chat is not.
                            let why = Say::told(&error).unwrap_or(Say::AgentFailed);
                            if why != Say::StoppedInChat {
                                self.say(now, turn, why.text().into(), &mut out);
                            }
                            self.fail(now, turn, error);
                        }
                    }
                    self.end(turn);
                }
            }
            In::News(agent, words) => {
                let turn = self.number();
                self.turns.insert(turn, Turn { agent, since: now, text: Some(String::new()), queued: false, waits: None, said: Vec::new() });
                self.say(now, turn, words, &mut out);
                self.end(turn);
            }
            In::Fault(agent, error) => drop(self.errors.insert(agent, (now + ERROR_STAYS, error))),
            In::Stuck(agent, Some(why)) => drop(self.stuck.insert(agent, why)),
            In::Stuck(agent, None) => drop(self.stuck.remove(&agent)),
            In::Ready(reading) => {
                if let Some(reading) = self.line.iter_mut().find(|r| r.id == reading) {
                    reading.ready = true;
                    self.made = now;
                }
            }
            In::Read(id, result) => {
                if let Some(at) = self.line.iter().position(|r| r.id == id) {
                    let reading = self.line.remove(at).unwrap();
                    let heard = self.playing.take_if(|playing| *playing == id).is_some();
                    let more = !self.line.is_empty() || self.turns.values().any(|t| t.agent == reading.agent);
                    if let Err(error) = result {
                        self.errors.insert(reading.agent, (now + ERROR_STAYS, error));
                    } else if heard && !more && self.ear.is_none() {
                        out.push(Do::Over { agent: reading.agent, words: reading.words });
                    }
                }
            }
            In::Aloud => self.anew(now, &mut out),
            In::Locked => {
                if let Some(ear) = self.ear.take_if(|ear| !ear.called) {
                    out.push(Do::Forget(ear.turn));
                }
                self.anew(now, &mut out);
            }
            In::Tick => {
                let made = self.made;
                self.line.iter_mut().filter(|r| now - r.since.max(made) >= NO_VOICE).for_each(|r| r.ready = true);
                let deaf = self.turns.iter().filter(|(_, turn)| turn.text.is_none() && now >= turn.since + NO_TEXT);
                for turn in deaf.map(|(id, _)| *id).collect::<Vec<_>>() {
                    self.fail(now, turn, Say::SpeechLate.text().into());
                    self.turns.remove(&turn);
                }
                match &self.ear {
                    Some(ear) if ear.called => {}
                    Some(ear) if ear.tapped && now - ear.last_voice >= NOBODY_SPOKE => {
                        if ear.voice >= VOICE {
                            self.take(now, &mut out);
                        } else {
                            out.push(Do::Forget(ear.turn));
                            self.ear = None;
                        }
                    }
                    Some(ear) if now - ear.since >= LONGEST => self.take(now, &mut out),
                    _ => {}
                }
            }
        }
        self.next(now, &mut out);
        self.draw(now, &mut out);
        out
    }

    /// Something broke in the middle of a step, so what is kept here may be wrong. Everything under way is let go, and
    /// each agent that had some of it says so. The numbers go on: what still arrives for the old ones is dropped.
    pub fn broke(&mut self, now: Duration) -> Vec<Do> {
        let old = std::mem::replace(self, Self { last: self.last, ..Self::default() });
        let mut out: Vec<Do> = old.ear.iter().filter(|ear| !ear.called).map(|ear| Do::Forget(ear.turn)).collect();
        out.extend(old.line.iter().map(|reading| Do::Hush(reading.id)));
        let busy = old.ear.into_iter().map(|ear| ear.agent).chain(old.turns.into_values().map(|turn| turn.agent));
        for agent in busy.chain(old.line.into_iter().map(|reading| reading.agent)) {
            self.errors.insert(agent, (now + ERROR_STAYS, Say::Broke.text().into()));
        }
        // It is not known which ones reached the screen.
        for agent in old.faces.into_keys() {
            let face = self.face(&agent);
            out.push(Do::Show { agent: agent.clone(), face: face.clone() });
            self.faces.insert(agent, face);
        }
        self.draw(now, &mut out);
        out
    }

    fn press(&mut self, now: Duration, agent: String, out: &mut Vec<Do>) {
        match &self.ear {
            // Held down with the key and the mouse at once.
            Some(ear) if !ear.called && !ear.tapped => return,
            // The second tap sends what was said. On another face, it also begins a turn with that one.
            Some(ear) if !ear.called => {
                let same = ear.agent == agent;
                self.take(now, out);
                if same {
                    return;
                }
            }
            _ => {}
        }
        self.quiet(now, &agent, out);
        let turn = self.open(now, agent.clone(), false);
        out.push(Do::Listen { turn, agent });
    }

    fn open(&mut self, now: Duration, agent: String, called: bool) -> Id {
        let turn = self.number();
        self.errors.remove(&agent);
        self.ear = Some(Ear { turn, agent, since: now, tapped: false, voice: 0, last_voice: now, called });
        turn
    }

    fn take(&mut self, now: Duration, out: &mut Vec<Do>) {
        if let Some(ear) = self.ear.take() {
            self.turns.insert(ear.turn, Turn { agent: ear.agent, since: now, text: None, queued: false, waits: None, said: Vec::new() });
            out.push(Do::Take(ear.turn));
        }
    }

    /// The person took the floor to talk to this agent: what is being read stops, and what this one still had to say
    /// is not read any more. The others wait for their turn, and one that had only begun starts again.
    fn quiet(&mut self, now: Duration, agent: &str, out: &mut Vec<Do>) {
        let cut = self.playing.take();
        for mut reading in std::mem::take(&mut self.line) {
            let begun = cut == Some(reading.id);
            if reading.agent == agent || begun {
                out.push(Do::Hush(reading.id));
            }
            if reading.agent == agent || (begun && now - reading.since >= HEARD) {
                continue;
            }
            if begun {
                self.again(now, &mut reading, out);
            }
            self.line.push_back(reading);
        }
    }

    /// Everything waiting is made again, now with a voice or without one.
    fn anew(&mut self, now: Duration, out: &mut Vec<Do>) {
        self.playing = None;
        for mut reading in std::mem::take(&mut self.line) {
            out.push(Do::Hush(reading.id));
            self.again(now, &mut reading, out);
            self.line.push_back(reading);
        }
    }

    fn again(&mut self, now: Duration, reading: &mut Reading, out: &mut Vec<Do>) {
        (reading.id, reading.since, reading.ready) = (self.number(), now, false);
        out.push(Do::Prepare { reading: reading.id, agent: reading.agent.clone(), words: reading.words.clone() });
    }

    fn text(&mut self, now: Duration, turn: Id, text: Result<Option<String>, String>, out: &mut Vec<Do>) {
        // Only the first text of a turn counts.
        let Some(open) = self.turns.get_mut(&turn).filter(|open| open.text.is_none()) else { return };
        match text {
            Ok(Some(text)) if !text.trim().is_empty() => {
                open.text = Some(text.clone());
                out.push(Do::Send { turn, agent: open.agent.clone(), text });
            }
            Ok(_) => {
                self.fail(now, turn, Say::NotHeard.text().into());
                self.turns.remove(&turn);
            }
            Err(error) => {
                self.fail(now, turn, error);
                self.turns.remove(&turn);
            }
        }
    }

    fn fail(&mut self, now: Duration, turn: Id, error: String) {
        if let Some(turn) = self.turns.get(&turn) {
            self.errors.insert(turn.agent.clone(), (now + ERROR_STAYS, error));
        }
    }

    fn say(&mut self, now: Duration, turn: Id, words: String, out: &mut Vec<Do>) {
        let Some(open) = self.turns.get(&turn) else { return };
        let agent = open.agent.clone();
        // Two things said in a row may enter the chat together and have one answer. It is read once.
        let known = self.turns.values().filter(|other| other.agent == agent).any(|other| other.said.contains(&words))
            || self.ended.iter().any(|other| other.agent == agent && other.at >= turn && other.said.contains(&words));
        if words.trim().is_empty() || known {
            return;
        }
        self.turns.get_mut(&turn).unwrap().said.push(words.clone());
        // "I will look into it" is of no use when the answer is here before it was read.
        while let Some(at) = self.line.iter().position(|r| r.turn == turn && self.playing != Some(r.id)) {
            out.push(Do::Hush(self.line.remove(at).unwrap().id));
        }
        let id = self.number();
        self.line.push_back(Reading { id, turn, agent: agent.clone(), words: words.clone(), since: now, ready: false });
        out.push(Do::Prepare { reading: id, agent, words });
    }

    fn end(&mut self, turn: Id) {
        if let Some(turn) = self.turns.remove(&turn) {
            self.ended.push_back(Ended { agent: turn.agent, at: self.last, said: turn.said });
            if self.ended.len() > 20 {
                self.ended.pop_front();
            }
        }
    }

    /// One voice at a time, and never while the person speaks. The first to be made is the first to be read, and each
    /// agent keeps its own order.
    fn next(&mut self, now: Duration, out: &mut Vec<Do>) {
        if self.ear.is_none()
            && self.playing.is_none()
            && let Some(at) =
                (0..self.line.len()).find(|&at| self.line[at].ready && self.line.iter().take(at).all(|before| before.agent != self.line[at].agent))
        {
            let first = &mut self.line[at];
            first.since = now;
            self.playing = Some(first.id);
            out.push(Do::Play(first.id));
        }
    }

    /// Something the person said to this agent is being answered now.
    fn working(&self, agent: &str) -> bool {
        self.turns.values().any(|turn| turn.agent == agent && !turn.queued)
    }

    fn face(&self, agent: &str) -> Face {
        if self.ear.as_ref().is_some_and(|ear| ear.agent == agent) {
            return Face::You;
        }
        if let Some(reading) = self.line.iter().find(|r| Some(r.id) == self.playing && r.agent == agent) {
            return Face::Talk(reading.id);
        }
        if let Some((_, error)) = self.errors.get(agent) {
            return Face::Error(error.clone());
        }
        if let Some(why) = self.stuck.get(agent) {
            return Face::Waits(why.clone());
        }
        match self.turns.values().rfind(|turn| turn.agent == agent) {
            Some(Turn { waits: Some(words), .. }) => Face::Waits(words.clone()),
            Some(turn) if turn.queued && !self.working(agent) => Face::Queue(turn.text.clone()),
            Some(turn) => Face::Think(turn.text.clone()),
            None if self.line.iter().any(|r| r.agent == agent) => Face::Think(None),
            None => Face::Idle,
        }
    }

    /// Each face is shown when it changes, and only then.
    fn draw(&mut self, now: Duration, out: &mut Vec<Do>) {
        self.errors.retain(|_, (until, _)| *until > now);
        let known = self.ear.iter().map(|e| &e.agent).chain(self.turns.values().map(|t| &t.agent)).chain(self.line.iter().map(|r| &r.agent));
        let agents: Vec<String> = known.chain(self.errors.keys()).chain(self.stuck.keys()).chain(self.faces.keys()).cloned().collect();
        for agent in agents {
            let face = self.face(&agent);
            if self.faces.get(&agent).unwrap_or(&Face::Idle) != &face {
                out.push(Do::Show { agent: agent.clone(), face: face.clone() });
                self.faces.insert(agent, face);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn done(out: &[Do]) -> Vec<&Do> {
        out.iter().filter(|d| !matches!(d, Do::Show { .. } | Do::Over { .. })).collect()
    }

    /// Holds the key, speaks and lets go. Gives the turn.
    fn speak(floor: &mut Floor, ms: u64, agent: &str, text: &str) -> Id {
        let Some(Do::Listen { turn, .. }) = floor.step(at(ms), In::Press(agent.into())).into_iter().find(|d| matches!(d, Do::Listen { .. })) else {
            panic!("the microphone did not open")
        };
        assert_eq!(done(&floor.step(at(ms + 1000), In::Lift)), [&Do::Take(turn)]);
        let out = floor.step(at(ms + 1100), In::Text(turn, Ok(Some(text.into()))));
        assert_eq!(done(&out), [&Do::Send { turn, agent: agent.into(), text: text.into() }]);
        turn
    }

    fn prepared(out: &[Do]) -> Option<Id> {
        out.iter().find_map(|d| if let Do::Prepare { reading, .. } = d { Some(*reading) } else { None })
    }

    #[test]
    fn a_tap_opens_and_the_next_one_sends() {
        let mut floor = Floor::default();
        assert!(matches!(done(&floor.step(at(0), In::Press("odin".into())))[..], [Do::Listen { turn: 1, .. }]));
        assert_eq!(done(&floor.step(at(80), In::Lift)), [] as [&Do; 0]);
        assert_eq!(done(&floor.step(at(4000), In::Press("odin".into()))), [&Do::Take(1)]);
        assert_eq!(done(&floor.step(at(4080), In::Lift)), [] as [&Do; 0]);
    }

    #[test]
    fn a_tap_by_accident_closes_by_itself() {
        let mut floor = Floor::default();
        floor.step(at(0), In::Press("odin".into()));
        floor.step(at(80), In::Lift);
        assert_eq!(done(&floor.step(at(9000), In::Tick)), [] as [&Do; 0]);
        let out = floor.step(at(10_000), In::Tick);
        assert_eq!(out, [Do::Forget(1), Do::Show { agent: "odin".into(), face: Face::Idle }]);
    }

    #[test]
    fn a_forgotten_second_tap_still_sends() {
        let mut floor = Floor::default();
        floor.step(at(0), In::Press("odin".into()));
        floor.step(at(80), In::Lift);
        (0..50).for_each(|i| drop(floor.step(at(1000 + i * 100), In::Voice(1))));
        assert_eq!(done(&floor.step(at(15_000), In::Tick)), [] as [&Do; 0]);
        assert_eq!(done(&floor.step(at(16_000), In::Tick)), [&Do::Take(1)]);
    }

    /// 20:17 on 2026-12-24: three things waiting, and the same words read three times.
    #[test]
    fn one_answer_to_three_messages_is_read_once() {
        let mut floor = Floor::default();
        let turns = [speak(&mut floor, 0, "odin", "a"), speak(&mut floor, 2000, "odin", "b"), speak(&mut floor, 4000, "odin", "c")];
        let mut read = 0;
        for turn in turns {
            read += usize::from(prepared(&floor.step(at(9000), In::Early(turn, "same".into()))).is_some());
        }
        for turn in turns {
            read += usize::from(prepared(&floor.step(at(9100), In::Answer(turn, Ok("same".into())))).is_some());
        }
        assert_eq!(read, 1);
        // Later, the same words are a new answer.
        let turn = speak(&mut floor, 20_000, "odin", "d");
        assert!(prepared(&floor.step(at(22_000), In::Answer(turn, Ok("same".into())))).is_some());
    }

    #[test]
    fn talking_to_one_does_not_lose_what_the_others_answered() {
        let mut floor = Floor::default();
        let (a, b) = (speak(&mut floor, 0, "odin", "a"), speak(&mut floor, 2000, "fernanda", "b"));
        let one = prepared(&floor.step(at(5000), In::Answer(a, Ok("one".into())))).unwrap();
        let two = prepared(&floor.step(at(5000), In::Answer(b, Ok("two".into())))).unwrap();
        assert_eq!(done(&floor.step(at(5100), In::Ready(one))), [&Do::Play(one)]);
        assert_eq!(done(&floor.step(at(5200), In::Ready(two))), [] as [&Do; 0], "one at a time");
        let out = floor.step(at(5300), In::Press("odin".into()));
        assert!(matches!(done(&out)[..], [Do::Hush(id), Do::Listen { .. }] if *id == one));
        assert_eq!(done(&floor.step(at(5400), In::Read(one, Ok(())))), [] as [&Do; 0], "a late end starts nothing");
        let turn = floor.last;
        assert_eq!(done(&floor.step(at(7000), In::Lift)), [&Do::Take(turn), &Do::Play(two)]);
    }

    #[test]
    fn turning_the_voices_off_silences_at_once_and_loses_nothing() {
        let mut floor = Floor::default();
        let (a, b) = (speak(&mut floor, 0, "odin", "a"), speak(&mut floor, 2000, "fernanda", "b"));
        let one = prepared(&floor.step(at(5000), In::Answer(a, Ok("one".into())))).unwrap();
        floor.step(at(5000), In::Answer(b, Ok("two".into())));
        assert_eq!(done(&floor.step(at(5100), In::Ready(one))), [&Do::Play(one)]);
        let out = floor.step(at(9000), In::Aloud);
        assert_eq!(done(&out).iter().filter(|step| matches!(step, Do::Hush(_))).count(), 2);
        let new = prepared(&out).unwrap();
        assert!(matches!(floor.face("odin"), Face::Think(_)));
        assert_eq!(done(&floor.step(at(9100), In::Ready(new))), [&Do::Play(new)]);
        assert_eq!(floor.face("odin"), Face::Talk(new));
    }

    #[test]
    fn an_agent_that_fails_says_so() {
        for (error, said) in [
            (Say::AgentSpent.text(), Some(Say::AgentSpent.text())),
            ("connection refused (os error 61)", Some(Say::AgentFailed.text())),
            (Say::StoppedInChat.text(), None),
        ] {
            let mut floor = Floor::default();
            let turn = speak(&mut floor, 0, "odin", "a");
            let out = floor.step(at(5000), In::Answer(turn, Err(error.into())));
            let words = out.iter().find_map(|step| if let Do::Prepare { words, .. } = step { Some(words.as_str()) } else { None });
            assert_eq!(words, said);
            assert_eq!(floor.face("odin"), Face::Error(error.into()));
        }
    }

    #[test]
    fn an_answer_cut_at_its_beginning_is_read_again() {
        for (cut, again) in [(6000, true), (8000, false)] {
            let mut floor = Floor::default();
            let turn = speak(&mut floor, 0, "odin", "a");
            let one = prepared(&floor.step(at(5000), In::Answer(turn, Ok("one".into())))).unwrap();
            assert_eq!(done(&floor.step(at(5100), In::Ready(one))), [&Do::Play(one)]);
            let out = floor.step(at(cut), In::Press("fernanda".into()));
            assert!(out.contains(&Do::Hush(one)));
            let Some(new) = prepared(&out) else {
                assert!(!again);
                continue;
            };
            assert!(again && new != one);
            assert_eq!(done(&floor.step(at(cut + 100), In::Ready(new))), [] as [&Do; 0], "not while the person speaks");
            assert!(floor.step(at(cut + 1000), In::Lift).contains(&Do::Play(new)));
        }
    }

    #[test]
    fn a_voice_that_never_comes_holds_nobody_and_its_words_are_shown() {
        let mut floor = Floor::default();
        let (a, b) = (speak(&mut floor, 0, "odin", "a"), speak(&mut floor, 2000, "fernanda", "b"));
        let one = prepared(&floor.step(at(5000), In::Early(a, "one".into()))).unwrap();
        let two = prepared(&floor.step(at(6000), In::Answer(b, Ok("two".into())))).unwrap();
        assert_eq!(done(&floor.step(at(6100), In::Ready(two))), [&Do::Play(two)]);
        floor.step(at(8000), In::Read(two, Ok(())));
        assert_eq!(done(&floor.step(at(36_000), In::Tick)), [] as [&Do; 0], "voices are still being made");
        assert_eq!(done(&floor.step(at(36_100), In::Tick)), [&Do::Play(one)]);
        assert_eq!(done(&floor.step(at(36_200), In::Ready(one))), [] as [&Do; 0]);
    }

    #[test]
    fn a_chat_that_waits_twice_says_it_twice() {
        let mut floor = Floor::default();
        floor.step(at(0), In::Press("odin".into()));
        let turn = floor.last;
        floor.step(at(1000), In::Lift);
        floor.step(at(1100), In::Text(turn, Ok(Some("hi".into()))));
        for _ in 0..2 {
            let steps = floor.step(at(2000), In::Waits(turn, "waiting for you".into()));
            let reading = steps.iter().find_map(|step| if let Do::Prepare { reading, .. } = step { Some(*reading) } else { None });
            floor.step(at(2100), In::Read(reading.expect("it is said"), Ok(())));
            assert_eq!(floor.face("odin"), Face::Waits("waiting for you".into()));
        }
        floor.step(at(3000), In::Queued(turn, false));
        assert_eq!(floor.face("odin"), Face::Think(Some("hi".into())));
    }

    #[test]
    fn a_transcription_that_never_ends_is_given_up() {
        let mut floor = Floor::default();
        floor.step(at(0), In::Press("odin".into()));
        floor.step(at(1000), In::Lift);
        floor.step(at(100_000), In::Tick);
        assert_eq!(floor.face("odin"), Face::Think(None));
        floor.step(at(181_000), In::Tick);
        assert_eq!(floor.face("odin"), Face::Error(Say::SpeechLate.text().into()));
        // And what comes too late is not sent.
        assert_eq!(done(&floor.step(at(190_000), In::Text(1, Ok(Some("hi".into()))))), Vec::<&Do>::new());
    }

    #[test]
    fn silence_is_not_sent() {
        let mut floor = Floor::default();
        floor.step(at(0), In::Press("odin".into()));
        floor.step(at(1000), In::Lift);
        let out = floor.step(at(1100), In::Text(1, Ok(None)));
        assert_eq!(out, [Do::Show { agent: "odin".into(), face: Face::Error(Say::NotHeard.text().into()) }]);
        assert_eq!(floor.step(at(8200), In::Tick), [Do::Show { agent: "odin".into(), face: Face::Idle }]);
    }

    #[test]
    fn a_microphone_that_fails_says_so() {
        let mut floor = Floor::default();
        floor.step(at(0), In::Press("odin".into()));
        let out = floor.step(at(50), In::Text(1, Err("no microphone".into())));
        assert_eq!(out, [Do::Show { agent: "odin".into(), face: Face::Error("no microphone".into()) }]);
        assert_eq!(floor.step(at(500), In::Lift), []);
    }

    #[test]
    fn a_call_by_name_takes_the_floor_without_the_key() {
        let mut floor = Floor::default();
        assert_eq!(done(&floor.step(at(0), In::Called("odin".into()))), [] as [&Do; 0]);
        assert!(matches!(done(&floor.step(at(2000), In::Heard("odin".into(), Some("hi".into()))))[..], [Do::Send { .. }]));
        floor.step(at(3000), In::Called("odin".into()));
        assert!(matches!(done(&floor.step(at(3500), In::Press("odin".into())))[..], [Do::Listen { .. }]), "the key wins");
        assert!(matches!(done(&floor.step(at(3600), In::Heard("odin".into(), Some("late".into()))))[..], [Do::Send { .. }]), "nothing said is lost");
        assert!(floor.listening(), "the key is still held");
    }

    #[test]
    fn what_an_agent_finds_out_later_is_read_in_its_turn() {
        let mut floor = Floor::default();
        let turn = speak(&mut floor, 0, "odin", "look into it");
        let first = prepared(&floor.step(at(3000), In::Answer(turn, Ok("On it.".into())))).unwrap();
        floor.step(at(3100), In::Ready(first));
        // The work ends while the first answer is still being read.
        let second = prepared(&floor.step(at(3200), In::News("odin".into(), "Found it.".into()))).unwrap();
        assert_eq!(done(&floor.step(at(3300), In::Ready(second))), [] as [&Do; 0]);
        assert_eq!(done(&floor.step(at(4000), In::Read(first, Ok(())))), [&Do::Play(second)]);
        let out = floor.step(at(5000), In::Read(second, Ok(())));
        assert!(out.contains(&Do::Show { agent: "odin".into(), face: Face::Idle }));
    }

    #[test]
    fn a_permission_asked_for_another_agent_shows_until_it_is_given() {
        let mut floor = Floor::default();
        let shows = |face| [Do::Show { agent: "odin".into(), face }];
        assert_eq!(floor.step(at(0), In::Stuck("odin".into(), Some("permission".into()))), shows(Face::Waits("permission".into())));
        assert_eq!(floor.step(at(500), In::Tick), []);
        assert_eq!(floor.step(at(9000), In::Stuck("odin".into(), None)), shows(Face::Idle));
    }

    #[test]
    fn a_slow_text_goes_to_the_one_it_was_said_to() {
        let mut floor = Floor::default();
        let sent = |out: Vec<Do>| out.into_iter().find_map(|d| if let Do::Send { agent, text, .. } = d { Some((agent, text)) } else { None });
        floor.step(at(0), In::Called("odin".into()));
        floor.step(at(3000), In::Called("fernanda".into()));
        assert_eq!(sent(floor.step(at(3500), In::Heard("odin".into(), Some("for odin".into())))), Some(("odin".into(), "for odin".into())));
        // Silence from the first one does not close the ears of the second.
        assert_eq!(sent(floor.step(at(3600), In::Heard("odin".into(), None))), None);
        assert_eq!(sent(floor.step(at(5000), In::Heard("fernanda".into(), Some("for her".into())))), Some(("fernanda".into(), "for her".into())));
        floor.step(at(5500), In::Called("odin".into()));
        floor.step(at(5600), In::Press("fernanda".into()));
        assert_eq!(sent(floor.step(at(5700), In::Heard("odin".into(), Some("before the key".into())))), Some(("odin".into(), "before the key".into())));
        assert!(floor.listening(), "her key is still held");
        floor.step(at(5800), In::Lift);
        floor.step(at(5900), In::Press("fernanda".into()));
        floor.step(at(6000), In::Called("odin".into()));
        floor.step(at(6100), In::Deaf);
        assert_eq!(sent(floor.step(at(6200), In::Heard("odin".into(), Some("late".into())))), Some(("odin".into(), "late".into())));
    }

    #[test]
    fn going_on_after_an_answer_does_not_cut_the_next_one() {
        let mut floor = Floor::default();
        let (a, b) = (speak(&mut floor, 0, "odin", "a"), speak(&mut floor, 2000, "fernanda", "b"));
        let one = prepared(&floor.step(at(5000), In::Answer(a, Ok("one".into())))).unwrap();
        floor.step(at(5100), In::Ready(one));
        let two = prepared(&floor.step(at(5200), In::Answer(b, Ok("two".into())))).unwrap();
        let out = floor.step(at(6000), In::Read(one, Ok(())));
        assert!(!out.iter().any(|d| matches!(d, Do::Over { .. })), "there is more to read");
        floor.step(at(6050), In::Follow("odin".into()));
        assert_eq!(done(&floor.step(at(6100), In::Ready(two))), [&Do::Play(two)]);
        let out = floor.step(at(7000), In::Read(two, Ok(())));
        assert!(out.contains(&Do::Over { agent: "fernanda".into(), words: "two".into() }));
        floor.step(at(7050), In::Follow("fernanda".into()));
        assert!(matches!(done(&floor.step(at(8000), In::Heard("fernanda".into(), Some("c".into()))))[..], [Do::Send { .. }]));
    }

    const TEAM: [&str; 6] = ["odin", "fernanda", "ana", "rui", "lia", "ivo"];

    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: u64) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) % sides
        }
    }

    #[test]
    fn a_locked_computer_hears_nobody_and_says_nothing() {
        let mut floor = Floor::default();
        floor.step(at(0), In::Press("odin".into()));
        floor.step(at(500), In::Voice(1));
        assert_eq!(done(&floor.step(at(900), In::Locked)), [&Do::Forget(1)]);
        assert_eq!(done(&floor.step(at(1000), In::Lift)), [] as [&Do; 0]);
        assert!(!floor.busy());
        let out = floor.step(at(2000), In::News("odin".into(), "Done.".into()));
        let [&Do::Prepare { reading, .. }] = done(&out)[..] else { panic!("{out:?}") };
        assert_eq!(done(&floor.step(at(2100), In::Ready(reading))), [&Do::Play(reading)]);
        // It is made again, for the screen to find it without a voice.
        let out = floor.step(at(2500), In::Locked);
        assert!(matches!(done(&out)[..], [Do::Hush(old), Do::Prepare { words, .. }] if *old == reading && words == "Done."), "{out:?}");
    }

    /// A person in a hurry and chats that delay, join, repeat and fail. Whatever the order, the rules hold.
    #[test]
    fn confusion() {
        for seed in 0..3000 {
            let mut dice = Dice(seed);
            let mut floor = Floor::default();
            // What is to happen, by time.
            let mut agenda: BTreeMap<(u64, u64), In> = BTreeMap::new();
            let mut entry = 0;
            let mut plan = |agenda: &mut BTreeMap<_, _>, ms: u64, event: In| {
                entry += 1;
                agenda.insert((ms, entry), event);
            };
            let mut ms = 0;
            for _ in 0..20 {
                ms += dice.roll(4000);
                let agent = TEAM[dice.roll(TEAM.len() as u64) as usize];
                plan(&mut agenda, ms, In::Press(agent.into()));
                plan(&mut agenda, ms + dice.roll(900), In::Lift);
            }
            for tick in 0..400 {
                plan(&mut agenda, tick * 500, In::Tick);
            }
            if seed % 4 == 0 {
                plan(&mut agenda, dice.roll(60_000), In::Locked);
            }
            let (mut mic, mut playing): (Option<Id>, Option<Id>) = (None, None);
            let mut hushed = Vec::new();
            let mut words_of: HashMap<Id, (String, String)> = HashMap::new();
            let mut played: Vec<(String, String)> = Vec::new();
            let mut waiting: HashMap<String, Vec<Id>> = HashMap::new();
            let mut answers = 0;
            // What was given to be read and the person has not heard yet.
            let mut owed: Vec<(String, String)> = Vec::new();
            let mut began = 0;
            let mut faces: HashMap<String, Face> = HashMap::new();

            while let Some(((ms, _), event)) = agenda.pop_first() {
                if let In::Read(id, _) = &event {
                    if matches!(&event, In::Read(_, Err(_))) && !hushed.contains(id) {
                        owed.retain(|one| *one != words_of[id]);
                    }
                    playing.take_if(|playing| playing == id);
                }
                let pressed = if let In::Press(agent) = &event { Some(agent.clone()) } else { None };
                let locked = matches!(event, In::Locked);
                for step in floor.step(at(ms), event) {
                    match step {
                        Do::Listen { turn, .. } => {
                            assert!(mic.is_none() && playing.is_none(), "seed {seed}: listening over something");
                            mic = Some(turn);
                            for _ in 0..dice.roll(25) {
                                plan(&mut agenda, ms + dice.roll(800), In::Voice(turn));
                            }
                        }
                        Do::Take(turn) => {
                            assert_eq!(mic.take(), Some(turn));
                            let text = match dice.roll(8) {
                                0 => Ok(None),
                                1 => Err("no".into()),
                                _ => Ok(Some(format!("t{turn}"))),
                            };
                            let when = ms + 100 + dice.roll(2000);
                            plan(&mut agenda, when, In::Text(turn, text.clone()));
                            plan(&mut agenda, when + dice.roll(500), In::Text(turn, text));
                        }
                        Do::Forget(turn) => assert_eq!(mic.take(), Some(turn)),
                        Do::Send { turn, agent, .. } => {
                            let queue = waiting.entry(agent).or_default();
                            queue.push(turn);
                            // The chat takes one message, or everything that waits, and answers it all with the same words.
                            if dice.roll(3) > 0 {
                                answers += 1;
                                let when = ms + dice.roll(9000);
                                for turn in queue.drain(..) {
                                    if dice.roll(2) == 0 {
                                        plan(&mut agenda, when + dice.roll(300), In::Early(turn, format!("early{answers}")));
                                        plan(&mut agenda, when + dice.roll(300), In::Early(turn, format!("early{answers}")));
                                    }
                                    let answer = if dice.roll(9) == 0 { Err("gone".into()) } else { Ok(format!("answer{answers}")) };
                                    plan(&mut agenda, when + 300 + dice.roll(300), In::Answer(turn, answer.clone()));
                                    plan(&mut agenda, when + 300 + dice.roll(900), In::Answer(turn, answer));
                                }
                            }
                        }
                        Do::Prepare { reading, agent, words } => {
                            owed.push((agent.clone(), words.clone()));
                            words_of.insert(reading, (agent, words));
                            let made = if dice.roll(12) == 0 { In::Read(reading, Err("voice".into())) } else { In::Ready(reading) };
                            plan(&mut agenda, ms + dice.roll(1500), made);
                        }
                        Do::Play(id) => {
                            assert!(mic.is_none() && playing.is_none(), "seed {seed}: speaking over something");
                            assert!(!hushed.contains(&id), "seed {seed}: read after being silenced");
                            playing = Some(id);
                            began = ms;
                            played.push(words_of[&id].clone());
                            owed.retain(|one| *one != words_of[&id]);
                            plan(&mut agenda, ms + 500 + dice.roll(5000), In::Read(id, Ok(())));
                        }
                        Do::Hush(id) => {
                            hushed.push(id);
                            let cut = playing.take_if(|playing| *playing == id).is_some();
                            if locked {
                                played.retain(|one| *one != words_of[&id]);
                            }
                            match &pressed {
                                // Only the one the person turned to loses its place, or one that was already heard.
                                Some(to) if *to != words_of[&id].0 => {
                                    assert!(cut, "seed {seed}: {:?} was lost", words_of[&id]);
                                    if ms - began < 2000 {
                                        played.retain(|one| *one != words_of[&id]);
                                    }
                                }
                                _ => owed.retain(|one| *one != words_of[&id]),
                            }
                            plan(&mut agenda, ms + dice.roll(300), In::Read(id, Ok(())));
                        }
                        Do::Over { .. } => assert!(mic.is_none() && playing.is_none()),
                        Do::Show { agent, face } => {
                            assert_ne!(faces.insert(agent, face.clone()), Some(face));
                        }
                    }
                }
                if agenda.is_empty() {
                    // What the chats still hold is answered at last.
                    for turn in waiting.values_mut().flat_map(|queue| queue.drain(..)) {
                        answers += 1;
                        plan(&mut agenda, ms + 100, In::Answer(turn, Ok(format!("answer{answers}"))));
                    }
                    if !agenda.is_empty() {
                        for tick in 0..60 {
                            plan(&mut agenda, ms + tick * 500, In::Tick);
                        }
                    }
                }
            }
            for (index, one) in played.iter().enumerate() {
                // Two failures are told with the same words.
                assert!(one.1 == Say::AgentFailed.text() || !played[..index].contains(one), "seed {seed}: {one:?} was read twice");
            }
            assert!(owed.is_empty(), "seed {seed}: never read: {owed:?}");
            assert!(mic.is_none() && playing.is_none(), "seed {seed}: left open");
            assert!(faces.values().all(|face| *face == Face::Idle), "seed {seed}: {faces:?}");
            assert!(floor.turns.is_empty() && floor.line.is_empty(), "seed {seed}");
        }
    }
}
