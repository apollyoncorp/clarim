//! Carries out what the floor decides. The microphone, the speaker and the screen are a `Stage`: the desktop has the
//! real one, and the tests have one without sound.
use crate::floor::{Do, Face, Floor, Id, In};
use crate::hub::{By, Early, Hub};
use crate::lang::{Say, shown};
use crate::voice::speakable;
use futures_util::FutureExt;
use serde_json::Value;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::Instant;

/// Where everything that happens is told.
pub type Tell = UnboundedSender<In>;

/// None of these may block: what takes time is done elsewhere, and its end is told.
pub trait Stage: Send + 'static {
    /// Opens the microphone, and tells `Voice` while there is a voice.
    fn listen(&mut self, turn: Id, agent: &str, tell: &Tell);
    /// Closes it, and tells `Text`.
    fn take(&mut self, turn: Id, tell: &Tell);
    fn forget(&mut self, turn: Id);
    /// Makes the voice, and tells `Ready`, or `Read` with the error.
    fn prepare(&mut self, reading: Id, agent: &str, words: &str, tell: &Tell);
    /// Tells `Read` at the end.
    fn play(&mut self, reading: Id, tell: &Tell);
    fn hush(&mut self, reading: Id);
    fn over(&mut self, _agent: &str, _words: &str) {}
    fn show(&mut self, agent: &str, face: &Face);
    /// Nobody knows who is at a locked computer.
    fn locked(&self) -> bool {
        false
    }
}

/// One failure would otherwise leave every face dead until Clarim opens again. The log has where it was.
fn safely(work: impl FnOnce()) -> bool {
    std::panic::catch_unwind(AssertUnwindSafe(work)).is_ok()
}

/// Never ends. `listening` is true while the key or the face keeps the microphone open.
pub async fn run(hub: Hub, mut stage: impl Stage, tell: Tell, mut told: UnboundedReceiver<In>, listening: Arc<AtomicBool>) {
    let mut floor = Floor::default();
    let start = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let mut events = hub.events();
    let mut locked = false;
    loop {
        let event = tokio::select! {
            event = told.recv() => match event {
                Some(event) => event,
                None => return,
            },
            Ok(event) = events.recv() => match around(&event) {
                Some(event) => event,
                None => continue,
            },
            _ = tick.tick() => {
                let before = std::mem::replace(&mut locked, floor.busy() && stage.locked());
                if locked && !before { In::Locked } else { In::Tick }
            }
        };
        let now = start.elapsed();
        if !safely(|| floor.step(now, event).into_iter().for_each(|step| carry(step, &hub, &mut stage, &tell))) {
            for step in floor.broke(now) {
                safely(|| carry(step, &hub, &mut stage, &tell));
            }
        }
        listening.store(floor.listening(), Ordering::Relaxed);
    }
}

fn carry(step: Do, hub: &Hub, stage: &mut impl Stage, tell: &Tell) {
    match step {
        Do::Listen { turn, agent } => stage.listen(turn, &agent, tell),
        Do::Take(turn) => stage.take(turn, tell),
        Do::Forget(turn) => stage.forget(turn),
        Do::Send { turn, agent, text } => {
            let (hub, tell) = (hub.clone(), tell.clone());
            tokio::spawn(async move {
                if AssertUnwindSafe(send(hub, turn, agent, text, tell.clone())).catch_unwind().await.is_err() {
                    let _ = tell.send(In::Answer(turn, Err(Say::Broke.text().into())));
                }
            });
        }
        Do::Prepare { reading, agent, words } => stage.prepare(reading, &agent, &words, tell),
        Do::Play(reading) => stage.play(reading, tell),
        Do::Hush(reading) => stage.hush(reading),
        Do::Over { agent, words } => stage.over(&agent, &words),
        Do::Show { agent, face } => stage.show(&agent, &face),
    }
}

/// What happens in a chat outside of what the person asked by voice.
fn around(event: &Value) -> Option<In> {
    let agent = event["agent"].as_str()?.to_owned();
    match event["kind"].as_str()? {
        "news" => Some(In::News(agent, speakable(event["text"].as_str()?))),
        "stuck" => Some(In::Stuck(agent, event["text"].as_str().map(str::to_owned))),
        _ => None,
    }
}

/// What the agent says early is always told before its answer.
async fn send(hub: Hub, turn: Id, agent: String, text: String, tell: Tell) {
    let (early, mut said) = unbounded_channel();
    let answer = hub.send_and_hear(By::Person, &agent, &text, Some(early));
    tokio::pin!(answer);
    let answer = loop {
        tokio::select! {
            biased;
            Some(early) = said.recv() => drop(tell.send(told(turn, early))),
            answer = &mut answer => break answer,
        }
    };
    while let Ok(early) = said.try_recv() {
        let _ = tell.send(told(turn, early));
    }
    let _ = tell.send(In::Answer(turn, answer.map(|words| speakable(&words)).map_err(|error| shown(&error))));
}

fn told(turn: Id, early: Early) -> In {
    match early {
        Early::Queued => In::Queued(turn, true),
        Early::Began => In::Queued(turn, false),
        Early::Waits(why) => In::Waits(turn, why.text().into()),
        Early::Said(words) => In::Early(turn, speakable(&words)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Breaks the first time it is asked to read, and writes down the rest.
    #[derive(Clone, Default)]
    struct Weak(Arc<Mutex<Vec<String>>>);

    impl Weak {
        fn note(&self, what: String) {
            self.0.lock().unwrap_or_else(|broken| broken.into_inner()).push(what);
        }
    }

    impl Stage for Weak {
        fn listen(&mut self, _: Id, agent: &str, _: &Tell) {
            self.note(format!("listen {agent}"));
        }
        fn take(&mut self, _: Id, _: &Tell) {}
        fn forget(&mut self, _: Id) {
            self.note("forget".into());
        }
        fn prepare(&mut self, reading: Id, _: &str, words: &str, tell: &Tell) {
            assert!(words != "bad", "a word that breaks it");
            let _ = tell.send(In::Ready(reading));
        }
        fn play(&mut self, reading: Id, tell: &Tell) {
            self.note(format!("play {reading}"));
            let _ = tell.send(In::Read(reading, Ok(())));
        }
        fn hush(&mut self, _: Id) {}
        fn show(&mut self, agent: &str, face: &Face) {
            self.note(match face {
                Face::Error(error) => format!("{agent}: {error}"),
                face => format!("{agent}: {face:?}"),
            });
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_failure_does_not_stop_the_others() {
        let (stage, (tell, told)) = (Weak::default(), unbounded_channel());
        tokio::spawn(run(Hub::default(), stage.clone(), tell.clone(), told, Arc::default()));
        let said = async |event: In| {
            let _ = tell.send(event);
            tokio::time::sleep(Duration::from_millis(1)).await;
            std::mem::take(&mut *stage.0.lock().unwrap_or_else(|broken| broken.into_inner()))
        };
        said(In::Press("ana".into())).await;
        let broke = Say::Broke.text();
        assert_eq!(said(In::News("bia".into(), "bad".into())).await, ["forget", &format!("ana: {broke}"), &format!("bia: {broke}")]);
        assert_eq!(said(In::News("caio".into(), "good".into())).await.last().unwrap(), "caio: Idle");
        assert_eq!(said(In::Press("ana".into())).await, ["listen ana", "ana: You"]);
    }
}
