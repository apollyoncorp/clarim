//! One conversation of Codex or of Muse Code. It takes one message at a time. What the person says while their last
//! one is being answered enters that turn, in an app that can take it there.
use crate::hub::Early;
use anyhow::{Context, Result};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{OwnedMutexGuard, oneshot};

pub type Told = Option<UnboundedSender<Early>>;

pub fn tell(early: &Told, what: Early) {
    drop(early.as_ref().map(|early| early.send(what)));
}

#[derive(Default)]
pub struct Line {
    door: Arc<tokio::sync::Mutex<()>>,
    /// Leads to the turn that answers the person now.
    turn: Mutex<Option<UnboundedSender<More>>>,
    /// How many times the person is waiting. They go before the agents.
    people: AtomicUsize,
}

/// Said while the turn runs.
pub struct More {
    pub text: String,
    early: Told,
    /// Without a word here, the turn ended before it could enter.
    entered: oneshot::Sender<()>,
    answer: oneshot::Sender<Result<String>>,
}

/// What a turn hears while it runs.
pub struct Turn {
    more: UnboundedReceiver<More>,
    /// Who hears what the agent tells: the last one to enter.
    early: Told,
    later: Vec<oneshot::Sender<Result<String>>>,
    said: bool,
    /// The next message waits for as long as this is kept.
    pub door: Option<OwnedMutexGuard<()>>,
}

impl Turn {
    pub fn new(early: Told, more: UnboundedReceiver<More>) -> Self {
        Self { more, early, later: Vec::new(), said: false, door: None }
    }

    pub fn tell(&self, what: Early) {
        tell(&self.early, what);
    }

    /// What it says before it goes to work ("I will look into it") is heard at once. Only the first: the rest of the
    /// work is told in the answer.
    pub fn works(&mut self, said: &str) {
        if !self.said && !said.trim().is_empty() {
            self.said = true;
            self.tell(Early::Said(said.into()));
        }
    }

    /// Never ends when nothing more can come.
    pub async fn more(&mut self) -> More {
        match self.more.recv().await {
            Some(more) => more,
            None => std::future::pending().await,
        }
    }

    /// The app took it. One that is dropped instead begins a turn of its own.
    pub fn enters(&mut self, more: More) {
        let _ = more.entered.send(());
        self.early = more.early;
        self.said = false;
        self.later.push(more.answer);
        self.tell(Early::Began);
    }

    /// The answer goes to the last thing the person said. For the ones before it, there is nothing to read.
    fn ends(mut self, answer: Result<String>) -> Result<String> {
        let Some(last) = self.later.pop() else { return answer };
        let _ = last.send(answer);
        for before in self.later {
            let _ = before.send(Ok(String::new()));
        }
        Ok(String::new())
    }
}

impl Line {
    /// `joins` is the text, for an app that takes words in the middle of a turn.
    pub async fn ask(&self, by_person: bool, joins: Option<&str>, early: Told, talk: impl AsyncFnOnce(&mut Turn) -> Result<String>) -> Result<String> {
        let joins = joins.filter(|_| by_person);
        let turn = self.turn.lock().clone();
        if let (Some(turn), Some(text)) = (turn, joins) {
            let ((entered, enters), (answer, comes)) = (oneshot::channel(), oneshot::channel());
            let _ = turn.send(More { text: text.into(), early: early.clone(), entered, answer });
            if enters.await.is_ok() {
                return comes.await.context("the turn was lost")?;
            }
        }
        let door = self.enter(by_person, &early).await;
        let (open, more) = unbounded_channel();
        let _open = joins.map(|_| Open::new(self, open));
        let mut turn = Turn::new(early, more);
        turn.door = Some(door);
        let answer = talk(&mut turn).await;
        turn.ends(answer)
    }

    async fn enter(&self, by_person: bool, early: &Told) -> OwnedMutexGuard<()> {
        if let Ok(door) = self.door.clone().try_lock_owned() {
            return door;
        }
        tell(early, Early::Queued);
        let _waiting = by_person.then(|| Waiting::new(&self.people));
        let door = loop {
            let door = self.door.clone().lock_owned().await;
            if by_person || self.people.load(Ordering::Relaxed) == 0 {
                break door;
            }
            drop(door);
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        tell(early, Early::Began);
        door
    }
}

/// Counts a person who waits, for as long as they do.
struct Waiting<'a>(&'a AtomicUsize);

impl<'a> Waiting<'a> {
    fn new(people: &'a AtomicUsize) -> Self {
        people.fetch_add(1, Ordering::Relaxed);
        Self(people)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The turn can be reached for as long as this is kept.
struct Open<'a>(&'a Line);

impl<'a> Open<'a> {
    fn new(line: &'a Line, turn: UnboundedSender<More>) -> Self {
        *line.turn.lock() = Some(turn);
        Self(line)
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        *self.0.turn.lock() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Takes `takes` more messages, and answers with the last one.
    async fn talk(turn: &mut Turn, first: &str, takes: usize) -> Result<String> {
        let mut last = first.to_owned();
        for _ in 0..takes {
            let more = turn.more().await;
            last.clone_from(&more.text);
            turn.enters(more);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        Ok(format!("about {last}"))
    }

    fn say(line: &Arc<Line>, by_person: bool, text: &'static str, takes: usize, order: &Arc<Mutex<Vec<(&'static str, String)>>>) {
        let (line, order) = (line.clone(), order.clone());
        tokio::spawn(async move {
            let answer = line.ask(by_person, Some(text), None, async |turn| talk(turn, text, takes).await).await.unwrap();
            order.lock().push((text, answer));
        });
    }

    async fn after(seconds: u64) {
        tokio::time::sleep(Duration::from_millis(seconds * 1000 + 100)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_last_thing_said_in_a_turn_is_answered() {
        let (line, answers) = (Arc::new(Line::default()), Arc::default());
        say(&line, true, "banana", 2, &answers);
        after(0).await;
        say(&line, true, "pear", 0, &answers);
        after(0).await;
        say(&line, true, "pineapple", 0, &answers);
        after(2).await;
        let mut answers = std::mem::take(&mut *answers.lock());
        answers.sort();
        assert_eq!(answers, [("banana", String::new()), ("pear", String::new()), ("pineapple", "about pineapple".into())]);
    }

    /// The turn ended without taking it, and it begins another one. Nothing is said twice.
    #[tokio::test(start_paused = true)]
    async fn too_late_for_the_turn_it_begins_another() {
        let (line, answers) = (Arc::new(Line::default()), Arc::default());
        say(&line, true, "banana", 0, &answers);
        after(0).await;
        say(&line, true, "pineapple", 0, &answers);
        after(3).await;
        assert_eq!(*answers.lock(), [("banana", "about banana".to_owned()), ("pineapple", "about pineapple".to_owned())]);
    }

    /// Nor do they enter the turn of an agent, whose answer goes to that agent.
    #[tokio::test(start_paused = true)]
    async fn the_person_goes_before_the_agents_that_wait() {
        let (line, answers) = (Arc::new(Line::default()), Arc::default());
        for (text, by_person) in [("one", false), ("two", false), ("three", false), ("mine", true)] {
            say(&line, by_person, text, 0, &answers);
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        after(5).await;
        let order: Vec<&str> = answers.lock().iter().map(|(text, _)| *text).collect();
        assert_eq!(order, ["one", "mine", "two", "three"]);
    }
}
