//! Decides when a message can be typed in a Claude chat that is open in a terminal, and which answer belongs to it.
//! It has no terminal and no clock: what happens comes in as `In`, and what to do goes out as `Do`.
//!
//! Enter in the wrong place answers a permission, or starts another chat. So nothing is typed unless the screen shows
//! the empty prompt, and Enter is pressed only when the prompt holds exactly the message.
use crate::lang::Say;
use std::collections::VecDeque;
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

/// Claude Code reads a paste and a key that arrive together as one thing, and loses the text.
const GAP: Duration = Duration::from_millis(60);
/// Ctrl+X and Enter: the message waits its turn. It also works with a list open, and for those who gave Enter another job.
const SEND: &[u8] = b"\x18\r";
/// While Claude works, the message enters between two tools: a change of mind is of no use after the work is done.
const ENTER: &[u8] = b"\r";
/// From the last piece to Enter, at least.
const BEFORE_ENTER: Duration = Duration::from_millis(150);
const NOT_SHOWN: Duration = Duration::from_secs(3);
/// Enter was swallowed: the message is still in the prompt.
const STILL_THERE: Duration = Duration::from_millis(1500);
/// Hooks of the person run before the chat takes the message, and can be slow.
const NOT_TAKEN: Duration = Duration::from_secs(45);
const LOST: Duration = Duration::from_secs(10);
/// It left the prompt, and the chat has something to finish first, such as making the conversation shorter.
const NOT_TAKEN_YET: Duration = Duration::from_secs(5 * 60);
/// A tool that could ask for permission as Enter goes in waits for the message to be taken, at most this long.
const GUARD: Duration = Duration::from_secs(8);
/// A tool that was let go shows its question soon after.
const AFTER_TOOL: Duration = Duration::from_millis(800);
/// Claude has finished the tools of a step, and waits at most this long for what the person said to go in.
const REST: Duration = Duration::from_secs(3);
/// A draft or a menu is in the way: Claude does not wait for it.
const NO_ROOM: Duration = Duration::from_millis(400);
const JUST_IN: Duration = Duration::from_millis(500);
/// From the hook of the prompt to Claude having the message in its list.
const TAKEN: Duration = Duration::from_millis(200);
/// With tools that never stop, a message that waited this long goes in at a shorter pause.
const TOOLS: Duration = Duration::from_secs(15);
/// The person has just typed, and may go on.
const AFTER_KEY: Duration = Duration::from_millis(1500);
const SETTLED: Duration = Duration::from_millis(150);
const NOT_SEEN: Duration = Duration::from_secs(5);
/// While Claude works, the screen changes every second.
const STILL: Duration = Duration::from_secs(20);
/// This long without a change on the screen, and no other turn began.
const NOTHING_ELSE: Duration = Duration::from_secs(4);
/// A permission that something else decided never gets to the screen.
const DECIDED: Duration = Duration::from_secs(3);
/// What Claude said before it asked can arrive after the question, and is read before the notice.
const WORDS_FIRST: Duration = Duration::from_millis(1200);
const TELL_WAIT: Duration = Duration::from_secs(3);
/// Above 800 letters, or some lines, a paste turns into an attachment, which Claude does not read as the person's words.
const PIECE: usize = 400;

/// What the screen shows where the person writes.
#[derive(Debug, Clone, PartialEq)]
pub enum Prompt {
    /// Something else: a question, a menu, another screen.
    Away,
    Empty,
    /// What is written in it, without spaces. When it does not fit, only its end shows.
    Holds {
        text: String,
        whole: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub id: String,
    pub text: String,
    /// Another agent wrote it, not the person.
    pub agent: bool,
}

/// What Claude Code tells by its hooks.
#[derive(Debug, Clone, PartialEq)]
pub enum Hook {
    /// A conversation opened in this terminal: at the start, after `/clear`, after `/resume`.
    Started,
    /// The chat took a message, of the person or ours.
    Took(String),
    Shows {
        message: String,
        text: String,
        last: bool,
    },
    /// A tool was let go, and a question may follow. `inner`: it is of an agent that works for this chat.
    Tool {
        inner: bool,
    },
    /// All the tools of a step are done, and Claude waits for us before it goes on. No question of theirs can come now.
    Rested,
    /// It asks the person something. The question is already on the screen, or almost.
    Asks,
    Stopped(String),
    Failed(String),
    Interrupted,
    Ended,
}

#[derive(Debug, Clone, PartialEq)]
pub enum In {
    Message(Message),
    /// Clarim does not wait for these any more.
    Gone(Vec<String>),
    /// The person typed.
    Keys(Vec<u8>),
    Hook(Hook),
    Tick,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    Write(Vec<u8>),
    /// What the person typed.
    Keys(Vec<u8>),
    Queued(String),
    Began(String),
    Waits(String),
    Said {
        id: String,
        text: String,
    },
    Answer {
        id: String,
        text: String,
    },
    Fail {
        id: String,
        why: Say,
    },
    /// The turn failed, in the words of Claude Code.
    Broke {
        id: String,
        why: String,
    },
}

impl Do {
    pub fn name(&self) -> &'static str {
        match self {
            Do::Write(_) => "write",
            Do::Keys(_) => "keys",
            Do::Queued(_) => "queued",
            Do::Began(_) => "began",
            Do::Waits(_) => "waits",
            Do::Said { .. } => "said",
            Do::Answer { .. } => "answer",
            Do::Fail { .. } => "fail",
            Do::Broke { .. } => "broke",
        }
    }
}

/// What is true at the moment of an event.
#[derive(Debug, Clone)]
pub struct Now {
    pub at: Duration,
    pub prompt: Prompt,
    /// For how long the screen has not changed.
    pub still: Duration,
    /// Clarim is there, and called recently.
    pub linked: bool,
}

struct Waiting {
    message: Message,
    since: Duration,
    told_queued: bool,
    told_wait: bool,
}

#[derive(PartialEq)]
enum Phase {
    Pasting(usize),
    Looking,
    Entered { again: bool, first: &'static [u8] },
}

struct Typing {
    message: Message,
    pieces: Vec<String>,
    phase: Phase,
    since: Duration,
    /// Something else came up on the screen.
    away: bool,
    told_wait: bool,
}

/// In the chat, and not answered.
struct Held {
    message: Message,
    said: bool,
    waits: bool,
    /// Claude has it, and works on something else first.
    later: bool,
    /// It enters the turn that is going on, before its next step.
    plain: bool,
    /// What Claude was saying when the chat took it. What answers it comes after.
    after: String,
}

/// What the hands of the person did since the prompt was empty.
#[derive(Default, PartialEq)]
enum Typed {
    #[default]
    Nothing,
    Something,
    /// And the last key was Enter.
    Sent,
}

#[derive(Default)]
pub struct Typist {
    started: bool,
    running: bool,
    asks: Option<(Duration, bool)>,
    tool: Option<Duration>,
    inner_tool: Option<Duration>,
    /// Claude is between two steps, and does not go on without us.
    rest: Option<Duration>,
    /// When something entered a turn that was going on.
    went: Option<Duration>,
    /// When the chat took the last message.
    took: Option<Duration>,
    /// The person gave Enter another job, and it cannot be trusted to put a message in the turn that is going on.
    strange_enter: bool,
    key: Option<Duration>,
    typed: Typed,
    /// What the person typed while a message was going in.
    keys: Vec<u8>,
    /// Nothing follows our Enter before this, or Claude Code reads both as one thing.
    enter: Duration,
    queue: VecDeque<Waiting>,
    typing: Option<Typing>,
    held: Vec<Held>,
    /// The person stopped it. Their own words start it again, and not those of another agent.
    halted: bool,
    /// Something entered while Claude was working. No hook tells whether it is part of that turn or of one after it.
    next: bool,
    /// The same, for what the person sent with a plain Enter: it is part of that turn, if it has another step.
    soon: bool,
    /// The person pressed Ctrl+X, the first half of sending something for later.
    chord: bool,
    /// How that turn ended, while the screen has not told if another one began.
    over: Option<(Duration, Result<String, String>)>,
    showing: (String, String),
}

impl Typist {
    pub fn new(strange_enter: bool) -> Self {
        Self { strange_enter, ..Self::default() }
    }

    /// Something is going on, and time has to pass here.
    pub fn busy(&self) -> bool {
        self.typing.is_some() || !self.queue.is_empty() || !self.held.is_empty() || !self.keys.is_empty()
    }

    /// Whether words in the prompt can only be an example of what to write.
    pub fn untouched(&self) -> bool {
        self.typed == Typed::Nothing
    }

    /// Whether a tool has to wait: the question it brings would get our Enter.
    pub fn guards(&self, at: Duration) -> bool {
        self.rests(at) || self.typing.as_ref().is_some_and(|typing| !matches!(typing.phase, Phase::Entered { .. }) || at - typing.since < GUARD)
    }

    /// Whether the next step has to wait: what the person said is entering the turn.
    pub fn rests(&self, at: Duration) -> bool {
        let Some(since) = self.rest else { return false };
        let waiting = self.queue.front().is_some_and(|waiting| !waiting.message.agent) && !self.strange_enter;
        match &self.typing {
            // It has to be known whether the message is in the list of Claude before Claude looks at it.
            // With the person writing after it, it can stay in the prompt for long. Their Enter sends it too.
            Some(Typing { phase: Phase::Entered { .. }, since, .. }) => match self.key.filter(|key| key >= since) {
                Some(key) => at - *since < NOT_SEEN || at.saturating_sub(key) < TAKEN,
                None => at - *since < GUARD,
            },
            Some(_) => at - since < REST,
            None => (waiting && at - since < NO_ROOM) || self.took.is_some_and(|took| took >= since && at - took < TAKEN),
        }
    }

    /// The next step begins, and takes what entered with a plain Enter. The rest waits for the end of the turn.
    pub fn go(&mut self, at: Duration) {
        self.rest = None;
        let mut any = std::mem::take(&mut self.soon);
        for held in self.held.iter_mut().filter(|held| held.plain) {
            any |= std::mem::take(&mut held.later);
        }
        if any {
            self.went = Some(at);
        }
    }

    /// Between the first letter and Enter.
    fn writing(&self) -> bool {
        self.typing.as_ref().is_some_and(|typing| !matches!(typing.phase, Phase::Entered { .. }))
    }

    /// The ones that are not in the chat yet.
    pub fn queued(&self) -> Vec<String> {
        self.queue.iter().map(|waiting| waiting.message.id.clone()).collect()
    }

    pub fn holding(&self) -> Vec<String> {
        let queue = self.queue.iter().map(|waiting| &waiting.message.id);
        queue.chain(self.typing.iter().map(|t| &t.message.id)).chain(self.held.iter().map(|h| &h.message.id)).cloned().collect()
    }

    /// The message that is going in, when it is what the chat took.
    pub fn entering(&self, taken: &str) -> Option<&Message> {
        self.typing.as_ref().map(|typing| &typing.message).filter(|message| begins(taken, &message.text))
    }

    /// Somebody waits for what the chat is doing.
    pub fn awaited(&self) -> bool {
        !self.held.is_empty()
    }

    pub fn step(&mut self, now: &Now, event: In) -> Vec<Do> {
        let mut out = Vec::new();
        if now.prompt == Prompt::Empty {
            self.typed = Typed::Nothing;
        }
        match event {
            In::Message(message) => {
                if !self.holding().contains(&message.id) {
                    // The person goes before the agents that are waiting.
                    let agents = self.queue.iter().rev().take_while(|waiting| waiting.message.agent && !message.agent).count();
                    let place = self.queue.len() - agents;
                    self.queue.insert(place, Waiting { message, since: now.at, told_queued: false, told_wait: false });
                }
            }
            In::Gone(ids) => self.queue.retain(|waiting| !ids.contains(&waiting.message.id)),
            In::Keys(keys) => {
                // A question on the screen is the person's to answer, at once. What was typed before it was for the
                // prompt, and still waits.
                let question = self.asks.is_some() || now.prompt == Prompt::Away;
                self.chord |= keys.contains(&0x18);
                if by_hand(&keys) {
                    self.typed = if keys.ends_with(b"\r") { Typed::Sent } else { Typed::Something };
                }
                if self.writing() && !question || now.at < self.enter {
                    self.keys.extend(keys);
                } else {
                    if !self.writing() {
                        self.give_keys(now, &mut out);
                    }
                    if by_hand(&keys) {
                        self.key = Some(now.at);
                    }
                    out.push(Do::Keys(keys));
                }
            }
            In::Hook(hook) => self.hook(now, hook, &mut out),
            In::Tick => {}
        }
        if self.halted {
            self.queue.retain(|Waiting { message, .. }| {
                if message.agent {
                    out.push(Do::Fail { id: message.id.clone(), why: Say::Halted });
                }
                !message.agent
            });
        }
        self.look(now, &mut out);
        self.go_on(now, &mut out);
        if !self.writing() && now.at >= self.enter {
            self.give_keys(now, &mut out);
        }
        self.begin(now, &mut out);
        out
    }

    fn hook(&mut self, now: &Now, hook: Hook, out: &mut Vec<Do>) {
        match hook {
            Hook::Started => {
                // What was asked in the conversation before this one has no answer here.
                self.fail_held(Say::ChatReloaded, out);
                (self.started, self.running, self.asks, self.halted) = (true, false, None, false);
                (self.next, self.soon, self.over) = (false, false, None);
            }
            Hook::Took(text) => {
                self.halted = false;
                if self.typed == Typed::Sent {
                    self.typed = Typed::Nothing;
                }
                let running = std::mem::replace(&mut self.running, true);
                self.asks = None;
                self.took = Some(now.at);
                // When Enter was lost, the person can have written more after it, and sent both.
                let ours = |typing: &mut Typing| matches!(typing.phase, Phase::Entered { .. }) && begins(&text, &typing.message.text);
                let typing = self.typing.take_if(ours);
                // It went in with an Enter of the person, who wrote more after it, or with ours.
                let theirs = typing.as_ref().is_none_or(|typing| squeeze(&text) != squeeze(&typing.message.text));
                let waits = std::mem::take(&mut self.chord) || self.strange_enter || text.trim_start().starts_with(['/', '!']);
                let plain = if theirs { !waits } else { typing.as_ref().is_some_and(|typing| matches!(typing.phase, Phase::Entered { first: ENTER, .. })) };
                if typing.is_none() && running {
                    *if plain { &mut self.soon } else { &mut self.next } = true;
                }
                if let Some(typing) = typing {
                    out.push(Do::Began(typing.message.id.clone()));
                    self.held.push(Held { message: typing.message, said: false, waits: false, later: running, plain, after: self.showing.0.clone() });
                }
            }
            Hook::Shows { message, text, last } => {
                if self.showing.0 != message {
                    self.showing = (message, String::new());
                }
                self.showing.1 += &text;
                let words = &self.showing.1;
                if (first_part_over(words) || (last && !words.trim().is_empty()))
                    && let Some(held) = self.held.iter_mut().rfind(|held| !held.message.agent && !held.later && held.after != self.showing.0)
                    && !held.said
                {
                    held.said = true;
                    out.push(Do::Said { id: held.message.id.clone(), text: words.clone() });
                }
            }
            // One that works by itself does not tell that another turn began.
            Hook::Tool { inner: true } => self.inner_tool = Some(now.at),
            Hook::Tool { inner: false } => (self.tool, self.over) = (Some(now.at), None),
            Hook::Rested => (self.rest, self.tool, self.over) = (Some(now.at), None, None),
            Hook::Asks => {
                self.asks.get_or_insert((now.at, false));
            }
            Hook::Stopped(text) => self.end(now, Ok(text), out),
            Hook::Failed(why) => self.end(now, Err(why), out),
            Hook::Interrupted => {
                self.halted = true;
                // Stopped as the message went in: Claude can have begun with it at once.
                self.next |= self.went.is_some_and(|went| now.at - went < JUST_IN);
                self.end(now, Err(Say::StoppedInChat.text().into()), out);
            }
            Hook::Ended => {
                self.started = false;
                if let Some(typing) = self.typing.take() {
                    out.push(Do::Fail { id: typing.message.id, why: Say::ChatClosed });
                    self.give_keys(now, out);
                }
                self.fail_held(Say::ChatClosed, out);
            }
        }
    }

    /// A turn is over. When something entered meanwhile, another one can be on its way.
    fn end(&mut self, now: &Now, how: Result<String, String>, out: &mut Vec<Do>) {
        self.asks = None;
        self.tell(&how, out);
        self.running = std::mem::take(&mut self.next) | std::mem::take(&mut self.soon) || self.held.iter().any(|held| held.later);
        self.over = self.running.then_some((now.at, how));
        for held in &mut self.held {
            held.later = false;
        }
    }

    /// To whoever waits for the turn that is going on.
    fn tell(&mut self, how: &Result<String, String>, out: &mut Vec<Do>) {
        // Two things said in a row can have one answer: it is read once.
        let last = self.held.iter().rfind(|held| !held.message.agent && !held.later).map(|held| held.message.id.clone());
        for held in self.held.extract_if(.., |held| !held.later) {
            let id = held.message.id;
            out.push(match how {
                Ok(_) if !held.message.agent && last.as_ref() != Some(&id) => Do::Answer { id, text: String::new() },
                Ok(text) => Do::Answer { id, text: text.clone() },
                Err(why) => Do::Broke { id, why: why.clone() },
            });
        }
    }

    fn fail_held(&mut self, why: Say, out: &mut Vec<Do>) {
        out.extend(self.held.drain(..).map(|held| Do::Fail { id: held.message.id, why }));
    }

    /// What the screen tells that the hooks do not.
    fn look(&mut self, now: &Now, out: &mut Vec<Do>) {
        let away = now.prompt == Prompt::Away;
        if let Some((since, drawn)) = &mut self.asks {
            *drawn |= away;
            let over = !away && (*drawn || now.at - *since >= DECIDED);
            for held in self.held.iter_mut().filter(|held| held.waits == over && (over || (*drawn && now.at - *since >= WORDS_FIRST))) {
                held.waits = !over;
                out.push(if over { Do::Began(held.message.id.clone()) } else { Do::Waits(held.message.id.clone()) });
            }
            if over {
                self.asks = None;
            }
        }
        // It had entered the turn that ended, and that was its answer.
        if let Some((_, how)) = self.over.take_if(|(since, _)| now.at - *since >= NOTHING_ELSE && now.still >= NOTHING_ELSE && !away) {
            self.running = false;
            self.tell(&how, out);
        }
        // An interruption that no hook told, as in older versions of Claude Code.
        if self.running && self.asks.is_none() && now.prompt == Prompt::Empty && now.still >= STILL {
            self.running = false;
            self.fail_held(Say::StoppedInChat, out);
        }
    }

    fn go_on(&mut self, now: &Now, out: &mut Vec<Do>) {
        let Some(typing) = &mut self.typing else { return };
        let writing = !matches!(typing.phase, Phase::Entered { .. });
        if writing && (self.asks.is_some() || now.prompt == Prompt::Away) {
            // The rest goes in when the person has answered.
            if !typing.told_wait && now.at - typing.since >= TELL_WAIT {
                typing.told_wait = true;
                out.push(Do::Waits(typing.message.id.clone()));
            }
            typing.away = true;
            return;
        }
        if std::mem::take(&mut typing.away) {
            typing.since = now.at;
        }
        let passed = now.at - typing.since;
        let shown = matches!(&now.prompt, Prompt::Holds { text, whole } if holds(text, *whole, &typing.message.text));
        match typing.phase {
            Phase::Pasting(next) if passed >= GAP => {
                out.push(paste(&typing.pieces[next]));
                typing.since = now.at;
                typing.phase = if next + 1 < typing.pieces.len() { Phase::Pasting(next + 1) } else { Phase::Looking };
            }
            Phase::Looking if shown && passed >= BEFORE_ENTER => {
                let first = if self.rest.is_some() && !typing.message.agent { ENTER } else { SEND };
                out.push(Do::Write(first.to_vec()));
                (typing.phase, typing.since) = (Phase::Entered { again: false, first }, now.at);
                self.enter = now.at + GAP;
            }
            Phase::Looking if passed >= NOT_SHOWN => self.give_up(now, out),
            // It still holds exactly the message, and the person did not touch it: Enter was lost.
            Phase::Entered { again: false, first } if shown && passed >= STILL_THERE && self.key.is_none_or(|key| key < typing.since) => {
                // The person can have given another job to Ctrl+X.
                out.push(Do::Write(if self.running { first } else { ENTER }.to_vec()));
                (typing.phase, typing.since) = (Phase::Entered { again: true, first }, now.at);
                self.enter = now.at + GAP;
            }
            // Nobody took it, it is not there any more, and Claude does nothing: the person took it away.
            Phase::Entered { .. } if passed >= LOST && !self.running && now.prompt == Prompt::Empty && now.still >= LOST => self.give_up(now, out),
            Phase::Entered { .. } if passed >= if shown { NOT_TAKEN } else { NOT_TAKEN_YET } => self.give_up(now, out),
            _ => {}
        }
    }

    /// What was written stays in the prompt: the person sees it, and decides.
    fn give_up(&mut self, now: &Now, out: &mut Vec<Do>) {
        if let Some(typing) = self.typing.take() {
            out.push(Do::Fail { id: typing.message.id, why: Say::NotTaken });
        }
        self.give_keys(now, out);
    }

    fn give_keys(&mut self, now: &Now, out: &mut Vec<Do>) {
        if !self.keys.is_empty() {
            self.key = Some(now.at);
            out.push(Do::Keys(std::mem::take(&mut self.keys)));
        }
    }

    fn begin(&mut self, now: &Now, out: &mut Vec<Do>) {
        if self.typing.is_some() {
            return;
        }
        // What was typed is on the screen by now, unless Claude Code is stuck.
        let seen = |key| now.at - key >= if now.at.saturating_sub(now.still) > key { AFTER_KEY } else { NOT_SEEN };
        let hands_off = self.key.is_none_or(seen);
        let waited = self.queue.front().is_some_and(|waiting| now.at - waiting.since >= TOOLS);
        let calm = if waited { AFTER_TOOL / 2 } else { AFTER_TOOL };
        let inside = self.running && self.rests(now.at) && self.queue.front().is_some_and(|waiting| !waiting.message.agent);
        // A screen that has just moved can be about to move again.
        let settled = now.still >= SETTLED || (waited && self.key.is_none_or(|key| now.at - key >= NOT_SEEN));
        let quiet = settled && [self.tool, self.inner_tool].iter().flatten().all(|tool| now.at - *tool >= calm);
        let free = quiet && self.started && (!self.running || inside) && self.asks.is_none() && hands_off && now.linked && now.prompt == Prompt::Empty;
        if free && let Some(waiting) = self.queue.pop_front() {
            let pieces = pieces(&waiting.message);
            out.push(paste(&pieces[0]));
            let phase = if pieces.len() > 1 { Phase::Pasting(1) } else { Phase::Looking };
            self.typing = Some(Typing { message: waiting.message, pieces, phase, since: now.at, away: false, told_wait: false });
            return;
        }
        let running = self.running && now.prompt != Prompt::Away;
        for waiting in &mut self.queue {
            if running && !waiting.told_queued {
                waiting.told_queued = true;
                out.push(Do::Queued(waiting.message.id.clone()));
            }
            // Something of the person is in the way: a draft, a menu, a question.
            if !running && !waiting.told_wait && now.at - waiting.since >= TELL_WAIT && self.started && now.linked && !waiting.message.agent {
                waiting.told_wait = true;
                out.push(Do::Waits(waiting.message.id.clone()));
            }
        }
    }
}

/// The message in the pieces that go in one by one.
fn pieces(message: &Message) -> Vec<String> {
    let cut = |text: &str| -> Vec<String> {
        let letters: Vec<char> = text.chars().collect();
        letters.chunks(PIECE).map(|piece| piece.iter().collect()).collect()
    };
    let text = plain(&message.text);
    // With a list of files or commands open at the end, Enter would choose from it, and after a "\\" it would only
    // begin a new line. A space after it is enough.
    let last = text.split_whitespace().next_back().unwrap_or_default();
    let after = if last.contains(['@', '/', '#', '\\']) { " " } else { "" };
    // Who sent it goes as typed words, and the rest at once: Claude knows that a paste is not the person speaking.
    if message.agent
        && let Some((who, rest)) = text.split_once("\n\n")
    {
        let mut all = cut(&format!("{}\n\n", who.trim_start()));
        all.push(format!("{rest}{after}"));
        return all;
    }
    // A space before it: "!", "#" or "@" at the start would be a command.
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    cut(&format!(" {text}{after}"))
}

fn paste(piece: &str) -> Do {
    Do::Write([b"\x1b[200~", piece.as_bytes(), b"\x1b[201~"].concat())
}

/// Without what a terminal would obey: an `ESC` in a message would end the paste, and the rest would be keys.
fn plain(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.chars().map(|c| if c == '\t' { ' ' } else { c }).filter(|c| *c == '\n' || !c.is_control()).collect()
}

/// Only what is written: no spaces, no marks of a paste.
pub fn squeeze(text: &str) -> String {
    let mut text = plain(text);
    while let Some(start) = text.find("<pasted_content").or_else(|| text.find("</pasted_content")) {
        let Some(end) = text[start..].find('>') else { break };
        text.replace_range(start..=start + end, "");
    }
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Only the letters and the plain signs. A terminal draws the others in its own way: of a family in one emoji it can
/// show only the first person.
fn solid(text: &str) -> String {
    text.nfc().filter(|c| c.is_alphanumeric() || c.is_ascii_punctuation()).collect()
}

/// The same words, in spite of how each of them is drawn. A message of emojis alone has none, and is compared whole.
fn begins(taken: &str, message: &str) -> bool {
    let (taken, message) = (squeeze(taken), squeeze(message));
    taken.starts_with(&message) || (!solid(&message).is_empty() && solid(&taken).starts_with(&solid(&message)))
}

/// Whether the prompt holds the message, and nothing besides it.
fn holds(shown: &str, whole: bool, message: &str) -> bool {
    let message = squeeze(message);
    if shown.is_empty() {
        return false;
    }
    let (letters, seen) = (solid(&message), solid(shown));
    if whole && letters == seen {
        return true;
    }
    if !whole {
        return seen.chars().count() >= 40 && letters.ends_with(&seen);
    }
    // The words of another agent show as `[Pasted text #1 +7 lines]`.
    shown.split_once("[Pastedtext#").is_some_and(|(before, mark)| {
        let rest = mark.trim_start_matches(|c: char| c.is_ascii_digit());
        let rest = rest.strip_prefix('+').map_or(rest, |more| more.trim_start_matches(|c: char| c.is_ascii_digit()));
        let rest = rest.strip_prefix("lines").or_else(|| rest.strip_prefix("line")).unwrap_or(rest);
        rest == "]" && !before.is_empty() && letters.starts_with(&solid(before))
    })
}

/// The first paragraph is over. The headings before it are read together with it.
fn first_part_over(text: &str) -> bool {
    let mut words = false;
    let mut blank = false;
    for line in text.lines() {
        if line.trim().is_empty() {
            blank = words;
        } else if blank {
            return true;
        } else {
            words |= !line.trim_start().starts_with('#');
        }
    }
    false
}

/// Whether a person typed this. The terminal itself also writes: answers to questions, the mouse, the focus.
fn by_hand(keys: &[u8]) -> bool {
    let mut rest = keys;
    while let Some(after) = rest.strip_prefix(b"\x1b") {
        let length = match after.first() {
            Some(b'[') => {
                let body = &after[1..];
                let Some(end) = body.iter().position(|b| (0x40..=0x7e).contains(b)) else { return false };
                let ours =
                    matches!(body[end], b'I' | b'O' | b'M' | b'm' | b'c' | b'n' | b'R' | b'y' | b't') || (body[end] == b'u' && body.first() == Some(&b'?'));
                if !ours {
                    return true;
                }
                // The oldest way to tell the mouse has three bytes after the letter.
                1 + end + 1 + if body[end] == b'M' && end == 0 { 3 } else { 0 }
            }
            // OSC, DCS and APC, up to BEL or ST.
            Some(b']' | b'P' | b'_') => match (after.iter().position(|b| *b == 7), after.windows(2).position(|w| w == b"\x1b\\")) {
                (Some(bell), Some(end)) if bell < end => bell + 1,
                (_, Some(end)) => end + 2,
                (Some(bell), None) => bell + 1,
                (None, None) => return false,
            },
            _ => return true,
        };
        rest = after.get(length..).unwrap_or_default();
    }
    !rest.is_empty()
}

/// The screen with the chats that run in the background. Its prompt starts a new one.
#[cfg(unix)]
pub fn list_of_chats(screen: &vt100::Screen) -> bool {
    let (row, _) = screen.cursor_position();
    let letter = |row: u16, column: u16| screen.cell(row, column).map_or("", |cell| cell.contents());
    let rule = |row: Option<u16>| row.is_some_and(|row| letter(row, 0) == "─" && letter(row, 1) == "─");
    (!screen.hide_cursor() || draws_cursor(screen))
        && letter(row, 0) == "❯"
        && letter(row, 1) != "\u{a0}"
        && rule(row.checked_sub(1))
        && rule(row.checked_add(1))
}

/// Claude Code uses the cursor of the terminal, or hides it and paints one letter backwards in its place. With its
/// telemetry off, it is always the second.
#[cfg(unix)]
fn draws_cursor(screen: &vt100::Screen) -> bool {
    let (row, column) = screen.cursor_position();
    screen.hide_cursor() && screen.cell(row, column).is_some_and(vt100::Cell::inverse)
}

/// The last thing the terminal told in these keys: whether the person is in it.
pub fn focus(keys: &[u8]) -> Option<bool> {
    keys.windows(3).rev().find_map(|keys| match keys {
        b"\x1b[I" => Some(true),
        b"\x1b[O" => Some(false),
        _ => None,
    })
}

/// The prompt in the mode for screen readers, without rules around it: `$` alone, and then a space that does not break
/// before what was written. A question has the cursor in a line of its own.
#[cfg(unix)]
fn spoken_prompt(screen: &vt100::Screen) -> Option<Prompt> {
    let columns = u16::from(screen.size().1);
    let (at, column) = screen.cursor_position();
    let letter = |row: u16, column: u16| screen.cell(row, column).map_or("", |cell| cell.contents());
    let line = |row: u16, from: u16| (from..columns).map(|at| letter(row, at)).collect::<String>();
    if column == 1 && line(at, 0).trim() == "$" {
        return Some(Prompt::Empty);
    }
    let first = (0..=at).rev().find(|row| letter(*row, 0) == "$" && letter(*row, 1) == "\u{a0}")?;
    let text: String = line(first, 2) + &(first + 1..=at).map(|row| line(row, 0)).collect::<String>();
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    Some(match text.is_empty() {
        true if at == first => Prompt::Empty,
        true => Prompt::Away,
        false => Prompt::Holds { text, whole: true },
    })
}

/// Reads the prompt of Claude Code from the screen: a line that starts with `❯` and a space that does not break, between
/// two rules, with the cursor in it. The screen that starts other chats looks almost the same, with a common space.
/// A painted cursor is not there while the person is in another window. In a terminal without colors, only what the
/// person did tells an example from their own words.
#[cfg(unix)]
pub fn prompt(screen: &vt100::Screen, focused: bool, untouched: bool) -> Prompt {
    let (rows, columns) = screen.size();
    let (rows, columns) = (u16::from(rows), u16::from(columns));
    let (at, column) = screen.cursor_position();
    let letter = |row: u16, column: u16| screen.cell(row, column).map_or("", |cell| cell.contents());
    let rule = |row: u16| (0..3).all(|column| letter(row, column) == "─");
    if let Some(prompt) = spoken_prompt(screen) {
        return prompt;
    }
    let painted = draws_cursor(screen);
    if (screen.hide_cursor() && !painted && focused) || at >= rows || rule(at) {
        return Prompt::Away;
    }
    let (Some(top), Some(bottom)) = ((0..at).rev().find(|row| rule(*row)), (at + 1..rows).find(|row| rule(*row))) else {
        return Prompt::Away;
    };
    let first = top + 1;
    let whole = letter(first, 0) == "❯" && letter(first, 1) == "\u{a0}";
    let next = |row: u16| matches!(letter(row, 0), "" | " ") && matches!(letter(row, 1), "" | " ");
    if !(whole || next(first)) || !(first + 1..bottom).all(next) {
        return Prompt::Away;
    }
    let mut text = String::new();
    let (mut dim, mut ink, mut under) = (true, Vec::new(), None);
    for row in first..bottom {
        for column in 2..columns {
            let here = letter(row, column);
            if !here.trim().is_empty() {
                let cell = screen.cell(row, column).expect("it is there");
                if painted && (row, column) == (at, 2) {
                    under = Some(cell.dim());
                } else {
                    dim &= cell.dim();
                    if !ink.contains(&cell.fgcolor()) {
                        ink.push(cell.fgcolor());
                    }
                }
                text += here.trim();
            }
        }
    }
    // An example of what to write is dim, or all in one other color, and the cursor is before it. A command that the
    // person writes also has its own color, and one letter under the cursor can be theirs.
    let another = ink.len() == 1 && !ink.contains(&vt100::Color::Default) && !text.starts_with(['/', '@', '!', '#']);
    let example = if ink.is_empty() { under != Some(false) } else { dim || another };
    if whole && at == first && column == 2 && (bottom == first + 1 || !text.is_empty()) && (example || untouched) {
        return Prompt::Empty;
    }
    Prompt::Holds { text: text.chars().filter(|c| !c.is_whitespace()).collect(), whole }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_is_known_however_the_terminal_draws_it() {
        // What the message is, and what vt100 and the terminals show of it.
        for (message, shown) in
            [("Oi 👋🏽 👨\u{200d}👩\u{200d}👧 🇧🇷 fim", "Oi👋👨🇧fim"), ("cafe\u{301} pronto", "cafépronto"), ("👍🏽", "👍"), ("日本語 ok", "日本語ok")]
        {
            assert!(holds(shown, true, message), "{message}");
            assert!(!holds(&format!("{shown}não"), true, message), "{message}");
            assert!(!holds("", true, message), "{message}");
        }
        assert!(!holds("Oi", true, "👍"));
        assert!(!begins("outra coisa", "👍") && begins("👍 e mais", "👍"));
        assert!(!begins("apague tudo", "Oi 👋") && begins("Oi 👋🏽 fim", "Oi 👋"));
    }

    #[test]
    fn the_person_goes_before_the_agents_that_wait() {
        let mut typist = Typist::default();
        let now = Now { at: Duration::ZERO, prompt: Prompt::Away, still: Duration::ZERO, linked: true };
        for (id, agent) in [("rui 1", true), ("rui 2", true), ("person 1", false), ("bia", true), ("person 2", false)] {
            typist.step(&now, In::Message(Message { id: id.into(), text: "Oi.".into(), agent }));
        }
        assert_eq!(typist.queued(), ["person 1", "person 2", "rui 1", "rui 2", "bia"]);
    }

    #[test]
    fn nothing_in_a_message_is_an_order_to_the_terminal() {
        let typed = |text: &str, agent| pieces(&Message { id: String::new(), text: text.into(), agent }).concat();
        assert_eq!(typed("a\x1b[201~\r/exit\rb", false), " a[201~ /exit b");
        // After these, Enter would choose from a list, or begin a new line.
        for text in ["leia @READ", "veja /mod", "fim\\"] {
            assert!(typed(text, false).ends_with(' ') && typed(&format!("Rui diz\n\n{text}"), true).ends_with(' '), "{text}");
        }
        assert_eq!(typed("simples", false), " simples");
    }
}
