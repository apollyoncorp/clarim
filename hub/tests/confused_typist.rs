//! Thousands of terminals that never were: a Claude Code that is slow, loses Enter, asks for permissions and works by
//! itself, and a person who types at the worst moment. The clock is a number, so hours pass in a second.
use clarim_hub::lang::Say;
use clarim_hub::typist::{Do, Hook, In, Message, Now, Prompt, Typist, squeeze};
use std::collections::{HashMap, VecDeque};
use std::time::Duration;

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let x = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        ((x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB) >> 33) % sides
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Shows {
    Prompt,
    Question,
    /// A menu the person opened.
    Menu,
}

/// Bytes on their way to Claude, and who wrote them.
struct Input {
    at: u64,
    made: u64,
    bytes: Vec<u8>,
    person: bool,
}

struct World {
    dice: Dice,
    now: u64,
    typist: Typist,
    // Claude.
    input: VecDeque<Input>,
    draft: String,
    shows: Shows,
    turn: Option<u64>,
    /// What the turn that is going on answers.
    asked: Vec<String>,
    queued: Vec<String>,
    /// Sent with Ctrl+X before Enter: they wait for the end of the turn.
    patient: Vec<String>,
    /// What each message was, and what it was answered with.
    said: HashMap<String, String>,
    swapped: Vec<String>,
    stuck: u64,
    /// A tool called its hook, and waits for the answer.
    tool: bool,
    /// Claude finished the tools of a step, and its hook was not answered.
    rest: bool,
    asking: Option<u64>,
    changed: u64,
    /// What the screen showed, and since when.
    screen: VecDeque<(u64, Prompt)>,
    hooks: Vec<(u64, Hook)>,
    // What has to be true at the end.
    submitted: Vec<String>,
    by_person: Vec<u8>,
    got_person: Vec<u8>,
    ended: HashMap<String, u32>,
    given_up: u32,
    answered: u32,
    swallowed: u32,
    /// In the middle of a turn.
    entered: u32,
    log: Vec<String>,
}

impl World {
    fn new(seed: u64) -> Self {
        Self {
            dice: Dice(seed.wrapping_mul(7919)),
            now: 0,
            typist: Typist::default(),
            input: VecDeque::new(),
            draft: String::new(),
            shows: Shows::Prompt,
            turn: None,
            asked: Vec::new(),
            queued: Vec::new(),
            patient: Vec::new(),
            said: HashMap::new(),
            swapped: Vec::new(),
            stuck: 0,
            tool: false,
            rest: false,
            asking: None,
            changed: 0,
            screen: VecDeque::from([(0, Prompt::Empty)]),
            hooks: Vec::new(),
            submitted: Vec::new(),
            by_person: Vec::new(),
            got_person: Vec::new(),
            ended: HashMap::new(),
            given_up: 0,
            answered: 0,
            swallowed: 0,
            entered: 0,
            log: Vec::new(),
        }
    }

    fn note(&mut self, line: String) {
        self.log.push(format!("{} {line}", self.now));
    }

    fn give(&mut self, event: In) {
        let now = Now {
            at: Duration::from_millis(self.now),
            prompt: self.screen.front().unwrap().1.clone(),
            still: Duration::from_millis(self.now.saturating_sub(self.changed)),
            linked: true,
        };
        for step in self.typist.step(&now, event) {
            self.note(format!("{step:?}"));
            let person = matches!(step, Do::Keys(_));
            match step {
                Do::Write(bytes) | Do::Keys(bytes) => {
                    // Now and then Claude is stuck: it reads nothing, and does nothing else.
                    if self.dice.roll(60) == 0 && self.now > self.stuck + 5000 {
                        self.stuck = self.now + 2500;
                    }
                    let late = self.dice.roll(120);
                    let at = (self.now + late).max(self.input.back().map_or(0, |last| last.at));
                    self.input.push_back(Input { at, made: self.now, bytes, person });
                }
                Do::Answer { id, text } => {
                    self.answered += 1;
                    if !text.is_empty() && !squeeze(&text).contains(&squeeze(&self.said[&id])) {
                        self.swapped.push(id.clone());
                    }
                    *self.ended.entry(id).or_default() += 1;
                }
                Do::Broke { id, .. } => *self.ended.entry(id).or_default() += 1,
                Do::Fail { id, why } => {
                    self.given_up += u32::from(matches!(why, Say::NotTaken | Say::ChatClosed));
                    *self.ended.entry(id).or_default() += 1;
                }
                _ => {}
            }
        }
    }

    fn hook(&mut self, hook: Hook) {
        let at = (self.now + 5 + self.dice.roll(80)).max(self.hooks.last().map_or(0, |last| last.0));
        self.hooks.push((at, hook));
    }

    fn draw(&mut self) {
        self.changed = self.now;
        let prompt = match self.shows {
            Shows::Prompt if self.draft.is_empty() => Prompt::Empty,
            Shows::Prompt => Prompt::Holds { text: squeeze(&self.draft), whole: true },
            _ => Prompt::Away,
        };
        let at = (self.now + self.dice.roll(150)).max(self.screen.back().unwrap().0);
        self.screen.push_back((at, prompt));
    }

    /// The hook is called at Enter, also when Claude works and keeps it for later.
    fn submit(&mut self, text: String, patient: bool) {
        self.submitted.push(text.clone());
        self.hook(Hook::Took(text.clone()));
        if patient { &mut self.patient } else { &mut self.queued }.push(text);
        if self.turn.is_none() {
            self.begin();
        }
    }

    /// All that is waiting enters together.
    fn begin(&mut self) {
        self.asked = std::mem::take(&mut self.patient);
        self.asked.append(&mut self.queued);
        self.turn = Some(self.now + 200 + self.dice.roll(6000));
    }

    fn read(&mut self, input: Input) {
        if input.person {
            self.got_person.extend(&input.bytes);
        }
        let text = String::from_utf8(input.bytes).unwrap();
        if let Some(paste) = text.strip_prefix("\x1b[200~").and_then(|t| t.strip_suffix("\x1b[201~")) {
            assert_eq!(self.shows, Shows::Prompt, "a paste went there\n{}", self.log.join("\n"));
            self.draft += paste;
            return self.draw();
        }
        // The terminal tells that the window came to the front. It is not a key.
        let patient = text.contains('\x18');
        for key in text.replace("\x1b[I", "").chars() {
            match (key, self.shows) {
                ('\r', Shows::Question | Shows::Menu) => {
                    assert!(input.person, "Enter answered {:?}\n{}", self.shows, self.log.join("\n"));
                    self.shows = Shows::Prompt;
                }
                ('\r', Shows::Prompt) if !input.person && self.dice.roll(12) == 0 => self.swallowed += 1,
                ('\r', Shows::Prompt) => {
                    let text = std::mem::take(&mut self.draft);
                    if text == "~menu" {
                        self.shows = Shows::Menu;
                    } else if !text.trim().is_empty() {
                        self.submit(text, patient);
                    }
                }
                // The first half of Ctrl+X and Enter.
                ('\x18', _) => {}
                ('\x1b', Shows::Question | Shows::Menu) => self.shows = Shows::Prompt,
                ('\x1b', Shows::Prompt) if self.turn.is_some() => {
                    self.turn = None;
                    self.hook(Hook::Interrupted);
                    if !self.queued.is_empty() || !self.patient.is_empty() {
                        self.begin();
                    }
                }
                ('\x1b', Shows::Prompt) => self.draft.clear(),
                (key, Shows::Prompt) => self.draft.push(key),
                _ => {}
            }
        }
        self.draw();
    }

    fn person(&mut self, keys: &str) {
        self.note(format!("person {keys:?}"));
        self.by_person.extend(keys.bytes());
        self.give(In::Keys(keys.as_bytes().to_vec()));
    }

    fn tick(&mut self) {
        self.now += 25;
        while self.screen.len() > 1 && self.screen[1].0 <= self.now {
            self.screen.pop_front();
        }
        let stuck = self.stuck > self.now;
        while !stuck && self.input.front().is_some_and(|input| input.at <= self.now) {
            let input = self.input.pop_front().unwrap();
            // Claude Code would read them as one thing, and the message would not go.
            let glued = input.bytes == b"\r" && !input.person && self.input.front().is_some_and(|next| next.made < input.made + 50);
            assert!(!glued, "keys came with Enter\n{}", self.log.join("\n"));
            self.read(input);
        }
        while self.hooks.first().is_some_and(|hook| hook.0 <= self.now) {
            let hook = self.hooks.remove(0).1;
            self.note(format!("{hook:?}"));
            if matches!(hook, Hook::Tool { .. }) {
                self.tool = true;
            } else {
                self.rest |= hook == Hook::Rested;
                self.give(In::Hook(hook));
            }
        }
        // The next step begins when the hook of the last one is answered, and takes what is waiting.
        if self.rest && !stuck && !self.typist.rests(Duration::from_millis(self.now)) {
            self.rest = false;
            self.typist.go(Duration::from_millis(self.now));
            self.entered += self.queued.len() as u32;
            self.asked.append(&mut self.queued);
        }
        // The tool goes on when its hook is answered. Its question shows by itself, and is told at the same time.
        if self.tool && !self.typist.guards(Duration::from_millis(self.now)) {
            self.tool = false;
            self.give(In::Hook(Hook::Tool { inner: true }));
            self.asking = Some(self.now + self.dice.roll(150));
        }
        if !stuck && self.asking.is_some_and(|at| at <= self.now) && self.shows == Shows::Prompt {
            self.asking = None;
            self.note("asks".into());
            self.shows = Shows::Question;
            self.hook(Hook::Asks);
            self.draw();
        }
        let resting = self.rest || self.hooks.iter().any(|hook| hook.1 == Hook::Rested);
        if !stuck && !resting && self.shows != Shows::Question && self.turn.is_some_and(|end| end <= self.now) {
            self.turn = None;
            // Between two tools, what is waiting can enter the turn that is going on.
            if self.dice.roll(3) == 0 {
                self.asked.append(&mut self.queued);
            }
            self.hook(Hook::Stopped(self.asked.join("\n")));
            if !self.queued.is_empty() || !self.patient.is_empty() {
                self.begin();
            }
            self.draw();
        }
        if self.turn.is_some() && !resting && !stuck && self.shows == Shows::Prompt && self.dice.roll(80) == 0 {
            self.hook(Hook::Rested);
        }
        // Something that works by itself asks at any moment.
        if self.shows == Shows::Prompt
            && self.asking.is_none()
            && !stuck
            && !self.tool
            && !self.hooks.iter().any(|h| matches!(h.1, Hook::Tool { .. }))
            && self.dice.roll(900) == 0
        {
            self.hook(Hook::Tool { inner: true });
        }
        // The person starts another conversation.
        let idle = !stuck && self.shows == Shows::Prompt && self.draft.is_empty() && self.input.is_empty() && self.turn.is_none();
        if idle && self.dice.roll(3000) == 0 {
            self.hook(Hook::Ended);
            self.hook(Hook::Started);
        }
        // While Claude works, the screen changes every second.
        if self.turn.is_some() && !stuck && self.now.is_multiple_of(1000) {
            self.changed = self.now;
        }
        self.give(In::Tick);
    }
}

fn one(seed: u64) -> [u32; 3] {
    let mut world = World::new(seed);
    world.hook(Hook::Started);
    let count = 2 + world.dice.roll(5) as usize;
    let mut said = Vec::new();
    let end = 200_000;
    let mut next = 500 + world.dice.roll(2000);
    while world.now < end {
        if said.len() < count && world.now >= next {
            let id = format!("m{}", said.len());
            let text = format!("say {seed} {} {}", said.len(), "word ".repeat(world.dice.roll(200) as usize));
            said.push(text.clone());
            world.said.insert(id.clone(), text.clone());
            world.note(format!("message {id}"));
            world.give(In::Message(Message { id, text, agent: false }));
            next = world.now + world.dice.roll(9000);
        }
        if world.now < end - 90_000 && world.dice.roll(120) == 0 {
            let keys = ["~a", "~menu\r", "~hello\r", "\x1b", "\x1b", "~z\x1b", "\r", "\x1b[I", "~x\r"][world.dice.roll(9) as usize];
            world.person(keys);
        } else if world.now < end - 5000 && world.dice.roll(200) == 0 && world.shows != Shows::Prompt {
            let key = if world.dice.roll(2) == 0 { "\r" } else { "\x1b" };
            world.person(key);
        } else if world.now >= end - 90_000 && world.now.is_multiple_of(5000) && !world.draft.is_empty() {
            // The person goes away, and leaves no draft behind.
            world.person("\x1b");
        }
        world.tick();
    }
    // A message that the person erased from the prompt while writing something else is given up after five minutes.
    while (0..said.len()).any(|index| !world.ended.contains_key(&format!("m{index}"))) && world.now < end + 700_000 {
        // Nobody writes any more, but a question is answered and a draft is erased.
        if world.now.is_multiple_of(5000) && (world.shows != Shows::Prompt || !world.draft.is_empty()) {
            world.person("\x1b");
        }
        world.tick();
    }
    let fail = |what: String| panic!("seed {seed}: {what}\n{}", world.log.join("\n"));
    // The answer to a question goes before what was already waiting for the prompt.
    let sorted = |keys: &[u8]| {
        let mut keys = keys.to_vec();
        keys.sort_unstable();
        keys
    };
    if sorted(&world.by_person) != sorted(&world.got_person) {
        fail(format!("{:?} was typed and {:?} arrived", world.by_person, world.got_person));
    }
    for (index, text) in said.iter().enumerate() {
        let times = world.submitted.iter().filter(|other| squeeze(other).starts_with(&squeeze(text))).count();
        let ends = world.ended.get(&format!("m{index}")).copied().unwrap_or(0);
        if times > 1 || ends != 1 {
            fail(format!("message {index} entered {times} times and ended {ends} times"));
        }
    }
    if !world.swapped.is_empty() {
        fail(format!("{:?} got the answer of something else", world.swapped));
    }
    // What was given up stays in the prompt, and the person may write after it.
    if world.given_up == 0
        && let Some(mixed) = world.submitted.iter().find(|text| text.contains("say ") && !said.iter().any(|one| squeeze(text).starts_with(&squeeze(one))))
    {
        fail(format!("what entered is not what was said: {mixed:?}"));
    }
    [world.answered, world.given_up, world.entered]
}

#[test]
fn enter_never_goes_to_the_wrong_place() {
    let rounds = std::env::var("ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(300);
    // In four pieces at the same time.
    let quarter = |piece: u64| (0..rounds).filter(move |seed| seed % 4 == piece).map(one).fold([0; 3], |a, b| [a[0] + b[0], a[1] + b[1], a[2] + b[2]]);
    let [answered, given_up, entered] = std::thread::scope(|scope| {
        let pieces: Vec<_> = (0..4).map(|piece| scope.spawn(move || quarter(piece))).collect();
        pieces.into_iter().map(|piece| piece.join().unwrap()).fold([0; 3], |a, b| [a[0] + b[0], a[1] + b[1], a[2] + b[2]])
    });
    println!("{answered} answers, {given_up} given up, {entered} entered in the middle of a turn");
    assert!(answered > rounds as u32);
}
