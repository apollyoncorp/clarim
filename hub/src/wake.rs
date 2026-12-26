//! Calling an agent by name, without touching anything: "Ei, Fernanda, ...".
//!
//! Sound is cut into phrases by the voice in it. Only the beginning of a phrase is turned into text, on this computer, and
//! a phrase that does not begin by calling someone is thrown away.
use crate::agents::Agent;
use crate::vad::{SURE, Vad};
use anyhow::Result;
use std::collections::VecDeque;
use std::time::Duration;

const FRAMES: usize = 50;
const LEAD: usize = FRAMES * 2 / 5;
/// Shorter than this is a click or a cough.
const SHORTEST: usize = FRAMES / 4;
const HEAD: usize = FRAMES * 11 / 5;
const LONGEST: usize = FRAMES * 90;
const PAUSE: usize = FRAMES * 3 / 5;
/// The person is allowed to think in the middle of a request.
const PAUSE_IN_REQUEST: usize = FRAMES * 11 / 10;
const PATIENCE: usize = FRAMES * 8;
/// After an answer, how long the person has to go on without calling again.
const PATIENCE_AFTER_ANSWER: usize = FRAMES * 7;

const GREETINGS: [&str; 13] = ["ei", "hey", "hei", "ey", "oi", "ok", "okay", "olá", "alô", "ô", "fala", "hi", "hello"];

/// Who a phrase calls, and what it says after the name. An agent may have other names, and a name of more than one
/// word is a phrase that calls it alone, without a greeting.
pub fn called(text: &str, agents: &[Agent]) -> Option<(String, String)> {
    let mut words = Vec::new();
    let mut start = None;
    for (at, c) in text.char_indices().chain([(text.len(), ' ')]) {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                words.push((text[from..at].to_lowercase(), at));
                start = None;
            }
            _ => {}
        }
    }
    // "Ei Odin" said fast is written "Iodin".
    if let Some((first, end)) = words.first() {
        let first = sound(first);
        for agent in agents {
            let glued = |name: &String| {
                let name = sound(name);
                name.len() > 3 && name.starts_with(['a', 'e', 'i', 'o', 'u']) && ["e", "i", "ei"].iter().any(|ei| first == format!("{ei}{name}"))
            };
            if std::iter::once(&agent.name).chain(&agent.calls).any(glued) {
                return Some((agent.id.clone(), text[*end..].trim_start_matches(|c: char| !c.is_alphanumeric()).to_owned()));
            }
        }
    }
    let greeted = words.first().is_some_and(|(word, _)| GREETINGS.contains(&word.as_str()));
    // And "E Odin".
    let faint = words.first().is_some_and(|(word, _)| word == "e" || word == "i");
    for agent in agents {
        for name in std::iter::once(&agent.name).chain(&agent.calls) {
            let name: Vec<String> = name.split_whitespace().map(sound).collect();
            let from = if name.len() > 1 && !greeted { 0 } else { 1 };
            let greeted = greeted || (faint && name.first().is_some_and(|name| name.starts_with(['a', 'e', 'i', 'o', 'u'])));
            if name.is_empty() || (from == 1 && !greeted) || words.len() < from + name.len() {
                continue;
            }
            if words[from..from + name.len()].iter().map(|(word, _)| sound(word)).eq(name.iter().cloned()) {
                let rest = &text[words[from + name.len() - 1].1..];
                return Some((agent.id.clone(), rest.trim_start_matches(|c: char| !c.is_alphanumeric()).to_owned()));
            }
        }
    }
    vocative(text, &words, agents)
}

/// "Odin, como está?", "Beleza, Odin.": a name set apart, near the beginning, is a call. "Falei com o Odin." is not.
fn vocative(text: &str, words: &[(String, usize)], agents: &[Agent]) -> Option<(String, String)> {
    const ABOUT: [&str; 36] = [
        "the", "to", "with", "of", "from", "and", "by", "for", "about", "at", "o", "a", "os", "as", "um", "uma", "do", "da", "de", "no", "na", "em", "ao",
        "pro", "pra", "para", "com", "sem", "por", "pelo", "pela", "que", "e", "ou", "é", "são",
    ];
    const TO_SOMEONE: [&str; 64] = [
        "me", "você", "cê", "eu", "continua", "abre", "fecha", "faz", "vê", "olha", "manda", "pode", "qual", "quais", "que", "quem", "quando", "quanto",
        "quantos", "como", "onde", "cadê", "por", "preciso", "quero", "vamos", "bora", "fala", "mostra", "para", "pausa", "escuta", "liga", "desliga", "what",
        "when", "where", "who", "how", "why", "can", "could", "please", "open", "show", "tell", "stop", "go", "check", "start", "roda", "põe", "coloca",
        "troca", "testa", "lembra", "procura", "pesquisa", "anota", "grava", "lê", "explica", "responde", "conta",
    ];
    for (at, (word, end)) in words.iter().enumerate().take(3) {
        let next = |by: usize| words.get(at + by).map_or("", |(word, _)| word.as_str());
        let apart = text[*end..].chars().next().is_none_or(|c| ",.!?…:;".contains(c))
            // The comma is often lost. "Odin continua" speaks to him, "Odin chegou" speaks about him.
            || at == 0 && (TO_SOMEONE.contains(&next(1)) || ["tá", "está"].contains(&next(1)) && ["me", "aí"].contains(&next(2)));
        if !apart || at > 0 && ABOUT.contains(&words[at - 1].0.as_str()) {
            continue;
        }
        let word = sound(word);
        if let Some(agent) = agents.iter().find(|agent| std::iter::once(&agent.name).chain(&agent.calls).any(|name| sound(name) == word)) {
            return Some((agent.id.clone(), text[*end..].trim_start_matches(|c: char| !c.is_alphanumeric()).to_owned()));
        }
    }
    None
}

/// What comes later than this after a voice ended is the person, even with the same words.
const RINGS: Duration = Duration::from_millis(1500);

/// Whether this is the agent's own voice, coming back from the speaker: the end of what it has just said. `after` is how
/// long after its end the phrase began.
pub fn echo(text: &str, said: &str, after: Duration) -> bool {
    let heard: Vec<String> = text.split_whitespace().map(sound).filter(|word| !word.is_empty()).collect();
    let said: Vec<String> = said.split_whitespace().map(sound).filter(|word| !word.is_empty()).collect();
    if after > RINGS {
        return false;
    }
    // "Yes" answers "yes or no?", and is not its echo: a word or two only are when nothing was said after them.
    if heard.len() < 3 {
        return said.ends_with(&heard) && after < RINGS / 2;
    }
    alike(&heard, &said[said.len().saturating_sub(heard.len() + 3)..])
}

fn alike(heard: &[String], said: &[String]) -> bool {
    heard.iter().filter(|word| said.contains(word)).count() * 5 >= heard.len() * 4
}

/// The same while the agent is still speaking: it can be any part of what it says. A word or two are the person.
pub fn parrot(text: &str, said: &str) -> bool {
    let heard: Vec<String> = text.split_whitespace().map(sound).filter(|word| !word.is_empty()).collect();
    let said: Vec<String> = said.split_whitespace().map(sound).filter(|word| !word.is_empty()).collect();
    heard.len() >= 3 && said.windows((heard.len() + 3).min(said.len()).max(1)).any(|part| alike(&heard, part))
}

/// Whether the person is only ending the conversation.
pub fn goodbye(text: &str) -> bool {
    let words: Vec<String> = text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(sound).collect();
    [
        "obrigado",
        "obrigada",
        "valeu",
        "tchau",
        "so isso",
        "era so isso",
        "mais nada",
        "nada nao",
        "beleza valeu",
        "ta bon obrigado",
        "thancs",
        "thanc iou",
        "bie",
        "goodbie",
        "that is all",
        "that s all",
        "nothing",
    ]
    .contains(&words.join(" ").as_str())
}

/// Whether a phrase begins with something that a greeting could have been taken for.
pub fn may_call(text: &str) -> bool {
    let first = text.split_whitespace().next().map(sound).unwrap_or_default();
    first.len() <= 6 && first.starts_with(['e', 'i', 'o', 'h'])
}

/// Whether the two readings of a phrase say the same thing after the call.
pub fn agree(plain: &str, expected: &str, agents: &[Agent]) -> bool {
    let Some((_, rest)) = called(expected, agents) else { return false };
    let heard: Vec<String> = plain.split_whitespace().map(sound).collect();
    let rest: Vec<String> = rest.split_whitespace().map(sound).collect();
    let same = rest.iter().filter(|word| heard.contains(word)).count();
    rest.len() >= 2 && same * 3 >= rest.len() * 2
}

/// Spellings of the same sound, such as `Odin` and `Odim`, become one.
fn sound(word: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let plain: String = word.to_lowercase().nfd().filter(|c| c.is_alphanumeric()).collect();
    let plain = plain.replace('y', "i").replace('k', "c");
    plain.strip_suffix('m').map(|stem| format!("{stem}n")).unwrap_or(plain)
}

#[derive(Debug, PartialEq)]
pub enum Do {
    /// Turn this into text and give it to `checked`.
    Check { phrase: u32, whole: bool, sound: Vec<f32> },
    /// The agent was called. When `alone`, nothing was asked yet and the next phrase is the request.
    Called { id: String, alone: bool },
    /// A request in sound. It may begin with the call itself.
    /// `again` when it follows an answer, without a new call.
    Hear { id: String, sound: Vec<f32>, again: bool },
    /// A request already in text.
    Ask { id: String, text: String },
    /// Called, but nothing was asked.
    GiveUp { id: String },
}

struct Call {
    id: String,
    /// The phrase that carries the request, once it begins.
    phrase: Option<u32>,
    patience: usize,
    again: bool,
}

/// Tells how sure it is, from 0 to 1, of a voice at the end of this sound.
type Judge = Box<dyn FnMut(&[f32]) -> f32>;
/// A voice under way ends below this, and not at the first doubt.
const STILL: f32 = 0.35;

pub struct Wake {
    judge: Judge,
    frame: usize,
    partial: Vec<f32>,
    lead: VecDeque<Vec<f32>>,
    loud: usize,
    quiet: usize,
    phrase: u32,
    talking: bool,
    sound: Vec<f32>,
    checked: bool,
    /// This phrase calls nobody: it is not kept.
    dropped: bool,
    last: Option<(u32, Vec<f32>)>,
    call: Option<Call>,
}

impl Wake {
    pub fn new(rate: u32) -> Result<Self> {
        let mut vad = Vad::new(rate)?;
        let mut sure = 0.0;
        Ok(Self::with(
            rate,
            Box::new(move |sound| {
                match vad.push(sound) {
                    Ok(frames) => sure = frames.last().copied().unwrap_or(sure),
                    Err(error) => crate::log::write(&format!("voice detector: {error:#}")),
                }
                sure
            }),
        ))
    }

    fn with(rate: u32, judge: Judge) -> Self {
        Self {
            judge,
            frame: rate as usize / FRAMES,
            partial: Vec::new(),
            lead: VecDeque::new(),
            loud: 0,
            quiet: 0,
            phrase: 0,
            talking: false,
            sound: Vec::new(),
            checked: false,
            dropped: false,
            last: None,
            call: None,
        }
    }

    /// Who is being listened to.
    pub fn who(&self) -> Option<&str> {
        self.call.as_ref().map(|call| call.id.as_str())
    }

    /// Someone was called, and the request has not begun.
    pub fn waiting(&self) -> bool {
        self.call.as_ref().is_some_and(|call| call.phrase.is_none())
    }

    /// Someone is speaking, and it is not known yet whether they call an agent.
    pub fn curious(&self) -> bool {
        self.call.is_none() && (self.last.is_some() || if self.talking { !self.dropped } else { self.loud > 1 })
    }

    /// The agent finished answering: for a moment, the person goes on without calling it.
    pub fn follow(&mut self, id: String) {
        if self.call.is_none() {
            // What was already heard and was for nobody stays so.
            let phrase = (self.talking && !self.dropped).then_some(self.phrase);
            self.call = Some(Call { id, phrase, patience: PATIENCE_AFTER_ANSWER, again: true });
        }
    }

    /// Forgets everything heard so far, and returns who was being listened to.
    pub fn reset(&mut self) -> Option<String> {
        self.partial.clear();
        self.lead.clear();
        self.sound = Vec::new();
        self.last = None;
        (self.loud, self.quiet, self.talking) = (0, 0, false);
        // A check still under way belongs to a phrase that is gone.
        self.phrase += 2;
        self.call.take().map(|call| call.id)
    }

    pub fn push(&mut self, sound: &[f32]) -> Vec<Do> {
        let mut out = Vec::new();
        self.partial.extend_from_slice(sound);
        while self.partial.len() >= self.frame {
            let frame: Vec<f32> = self.partial.drain(..self.frame).collect();
            self.step(frame, &mut out);
        }
        out
    }

    fn step(&mut self, frame: Vec<f32>, out: &mut Vec<Do>) {
        let sure = (self.judge)(&frame);
        let mine = self.call.as_ref().is_some_and(|call| call.phrase == Some(self.phrase));

        if !self.talking {
            self.loud = if sure >= SURE { self.loud + 1 } else { self.loud.saturating_sub(1) };
            self.lead.push_back(frame);
            if self.lead.len() > LEAD {
                self.lead.pop_front();
            }
            if self.loud >= 4 {
                self.talking = true;
                self.phrase += 1;
                self.sound = self.lead.drain(..).flatten().collect();
                (self.quiet, self.checked, self.dropped) = (0, false, false);
                if let Some(call) = &mut self.call
                    && call.phrase.is_none()
                {
                    call.phrase = Some(self.phrase);
                }
            } else if let Some(call) = &mut self.call {
                call.patience = call.patience.saturating_sub(1);
                if call.patience == 0 {
                    out.push(Do::GiveUp { id: self.call.take().unwrap().id });
                }
            }
            return;
        }

        if !self.dropped {
            self.sound.extend(frame);
        }
        if sure >= STILL {
            self.loud += 1;
            self.quiet = 0;
        } else {
            self.quiet += 1;
        }
        let frames = self.sound.len() / self.frame;
        if !mine && !self.checked && frames >= HEAD {
            self.checked = true;
            out.push(Do::Check { phrase: self.phrase, whole: false, sound: self.sound.clone() });
        }
        if self.quiet < if mine { PAUSE_IN_REQUEST } else { PAUSE } && frames < LONGEST {
            return;
        }
        let sound = std::mem::take(&mut self.sound);
        let short = std::mem::take(&mut self.loud) < SHORTEST;
        self.talking = false;
        if mine {
            let call = self.call.take().unwrap();
            if short {
                self.call = Some(Call { phrase: None, ..call });
            } else {
                out.push(Do::Hear { id: call.id, sound, again: call.again });
            }
        } else if !short && !self.dropped {
            if !self.checked {
                out.push(Do::Check { phrase: self.phrase, whole: true, sound: sound.clone() });
            }
            self.last = Some((self.phrase, sound));
        }
    }

    /// The text of a `Check`. The person may have gone on speaking meanwhile.
    pub fn checked(&mut self, phrase: u32, whole: bool, text: &str, agents: &[Agent]) -> Vec<Do> {
        let found = called(text, agents).filter(|_| self.call.is_none() && phrase + 1 >= self.phrase);
        let Some((id, rest)) = found else {
            if self.talking && self.phrase == phrase {
                self.dropped = true;
                self.sound = Vec::new();
            }
            self.last.take_if(|(last, _)| *last == phrase);
            return Vec::new();
        };
        let alone = whole && rest.is_empty();
        let mut out = vec![Do::Called { id: id.clone(), alone }];
        if whole && !alone {
            out.push(Do::Ask { id, text: rest });
            return out;
        }
        // The request is in the phrase that was checked, or in the one after it.
        let carries = if alone { phrase + 1 } else { phrase };
        match self.last.take() {
            Some((last, sound)) if last == carries => out.push(Do::Hear { id, sound, again: false }),
            _ => {
                let phrase = (self.talking && self.phrase == carries).then_some(carries);
                self.call = Some(Call { id, phrase, patience: PATIENCE, again: false });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listener() -> Wake {
        Wake::with(16000, Box::new(|sound| if sound.iter().any(|s| s.abs() > 0.01) { 1.0 } else { 0.0 }))
    }

    fn agents() -> Vec<Agent> {
        serde_json::from_value(serde_json::json!([
            {"id": "odin", "name": "Odin", "app": "claude", "session": "1", "calls": ["Jim", "bom dia chefe"]},
            {"id": "fernanda", "name": "Fernanda", "app": "claude", "session": "2"},
        ]))
        .unwrap()
    }

    #[test]
    fn a_call_is_a_greeting_and_a_name() {
        let found = |text: &str| called(text, &agents());
        let some = |id: &str, rest: &str| Some((id.to_owned(), rest.to_owned()));
        assert_eq!(found("Ei, Fernanda, quanto falta?"), some("fernanda", "quanto falta?"));
        assert_eq!(found("Ei Fernanda."), some("fernanda", ""));
        assert_eq!(found("Oi, Odim. Tudo certo?"), some("odin", "Tudo certo?"));
        assert_eq!(found("Iodin, me diz"), some("odin", "me diz"));
        assert_eq!(found("Eodin."), some("odin", ""));
        assert_eq!(found("Ô, Jim, meu amigo"), some("odin", "meu amigo"));
        assert_eq!(found("Bom dia, chefe. O que temos?"), some("odin", "O que temos?"));
        assert_eq!(found("Odin."), some("odin", ""));
        assert_eq!(found("Odin, como está o projeto?"), some("odin", "como está o projeto?"));
        assert_eq!(found("Beleza, Odin. Continua."), some("odin", "Continua."));
        assert_eq!(found("Odin continua de onde parou."), some("odin", "continua de onde parou."));
        assert_eq!(found("Odin tá me ouvindo?"), some("odin", "tá me ouvindo?"));
        assert_eq!(found("Hi Odin run the tests"), some("odin", "run the tests"));
        assert_eq!(found("Hello Fernanda."), some("fernanda", ""));
        for text in [
            "Fernanda disse que chega",
            "Odin tá doente",
            "Fernanda chegou.",
            "Falei com Odin.",
            "Eu e a Fernanda, juntos",
            "Vi o Odin, ontem",
            "O nome dele é Odin.",
        ] {
            assert_eq!(found(text), None, "{text}");
        }
        for text in ["A Fernanda chegou.", "O Odin falou.", "Ei, Fernando.", "Fala com a Fernanda", "Ei", ""] {
            assert_eq!(found(text), None, "{text}");
        }
    }

    #[test]
    fn noise_is_not_a_call() {
        assert!(may_call("Eis em que horas são?") && !may_call("A Fernanda chegou."));
        assert!(agree("Eis em que horas são?", "Ei, Jim. Que horas são?", &agents()));
        assert!(!agree("E aí", "Ei, Fernanda.", &agents()));
        assert!(!agree("E aí", "Ei, Fernanda. Ei, Fernanda.", &agents()));
        assert_eq!(called("E Odin, me diz", &agents()).unwrap().0, "odin");
        assert_eq!(called("E Fernanda chegou", &agents()), None);
    }

    /// Seconds of voice, or of silence when negative.
    fn feed(wake: &mut Wake, seconds: f32) -> Vec<Do> {
        let level = if seconds > 0.0 { 0.1 } else { 0.0005 };
        wake.push(&(0..(seconds.abs() * 16000.0) as usize).map(|i| if i % 2 == 0 { level } else { -level }).collect::<Vec<_>>())
    }

    #[test]
    fn a_long_request_is_heard_to_the_end() {
        let mut wake = listener();
        assert_eq!(feed(&mut wake, -2.0), []);
        assert!(matches!(feed(&mut wake, 3.0)[..], [Do::Check { phrase: 1, whole: false, .. }]));
        assert_eq!(wake.checked(1, false, "Ei, Fernanda, abre a", &agents()), [Do::Called { id: "fernanda".into(), alone: false }]);
        assert_eq!(wake.who(), Some("fernanda"));
        assert_eq!(feed(&mut wake, -1.0), [], "a pause does not end the request");
        assert_eq!(feed(&mut wake, 2.0), []);
        let done = feed(&mut wake, -1.5);
        assert!(matches!(&done[..], [Do::Hear { id, sound, again: false }] if id == "fernanda" && sound.len() > 16000 * 6), "{}", done.len());
        assert_eq!(wake.who(), None);
    }

    #[test]
    fn after_the_name_alone_comes_the_request() {
        let mut wake = listener();
        feed(&mut wake, -1.0);
        assert_eq!(feed(&mut wake, 0.8), []);
        assert!(matches!(feed(&mut wake, -1.0)[..], [Do::Check { phrase: 1, whole: true, .. }]));
        // The request begins, and even ends, before the name is recognized.
        feed(&mut wake, 1.0);
        let next = feed(&mut wake, -1.0);
        assert!(matches!(next[..], [Do::Check { phrase: 2, whole: true, .. }]));
        assert!(matches!(&wake.checked(1, true, "Ei, Odin.", &agents())[..], [Do::Called { alone: true, .. }, Do::Hear { .. }]));

        let mut wake = listener();
        feed(&mut wake, 0.8);
        feed(&mut wake, -1.0);
        assert_eq!(wake.checked(1, true, "Ei, Odin.", &agents()), [Do::Called { id: "odin".into(), alone: true }]);
        assert_eq!(feed(&mut wake, -9.0), [Do::GiveUp { id: "odin".into() }]);
    }

    #[test]
    fn after_an_answer_the_person_goes_on() {
        let mut wake = listener();
        feed(&mut wake, -1.0);
        wake.follow("odin".into());
        feed(&mut wake, 3.0);
        assert!(matches!(&feed(&mut wake, -1.2)[..], [Do::Hear { id, again: true, .. }] if id == "odin"));
        wake.follow("odin".into());
        assert_eq!(feed(&mut wake, -8.0), [Do::GiveUp { id: "odin".into() }]);
        let (said, soon) = ("Tranquilo, fico aqui. Quando puder, é só me chamar.", Duration::from_millis(500));
        assert!(echo("Quando puder, é só me chamar.", said, soon));
        assert!(echo("me chamar", said, soon));
        assert!(!echo("Então abre o relatório de ontem", said, soon));
        assert!(!echo("Quando puder, é só me chamar.", said, Duration::from_secs(3)), "said again by the person");
        // An answer made of the words of the question.
        assert!(!echo("Sim.", "Quer que eu envie, sim ou não?", soon));
        assert!(!echo("Pode fazer", "Posso fazer agora?", soon));
        assert!(!echo("Não.", "Quer que eu envie, sim ou não?", Duration::from_millis(1200)));
        let saying = "Fechei os defeitos. Ei, Fernanda, pode mandar o relatório de vendas. Depois eu preparo o resumo da semana.";
        assert!(parrot("Fernanda, pode mandar o relatório", saying) && parrot("depois eu preparo", saying));
        assert!(!parrot("Fernanda", saying) && !parrot("Ei, Fernanda, quanto falta para o Natal?", saying) && !parrot("", ""));
        assert!(goodbye("Valeu!") && goodbye("Era só isso.") && !goodbye("Valeu, agora abre o chat"));
    }

    #[test]
    fn what_calls_nobody_is_not_kept() {
        let mut wake = listener();
        feed(&mut wake, 3.0);
        assert_eq!(wake.checked(1, false, "A Fernanda disse que", &agents()), []);
        assert!(wake.sound.is_empty());
        assert_eq!(feed(&mut wake, 5.0), []);
        assert_eq!(feed(&mut wake, -1.0), []);
        assert!(wake.last.is_none() && wake.sound.is_empty());
        assert_eq!(feed(&mut wake, 0.12), [], "a click is not a phrase");
        assert_eq!(feed(&mut wake, -1.0), []);
        // The key was pressed while a name was being checked.
        feed(&mut wake, 0.8);
        assert!(matches!(feed(&mut wake, -1.0)[..], [Do::Check { .. }]));
        let phrase = wake.phrase;
        wake.reset();
        assert_eq!(wake.checked(phrase, true, "Ei, Odin.", &agents()), []);
    }
}
