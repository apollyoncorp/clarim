//! The language of the person: `language` in `settings.json`, or the one of the system. The screen speaks Portuguese and
//! English. What is said may be in any language the transcription and the voices know.
use serde::{Deserialize, Serialize};
use std::fmt;

/// A code of two letters, such as `pt` or `en`.
pub fn code() -> String {
    let chosen = crate::settings::load().language.or_else(sys_locale::get_locale).unwrap_or_default();
    let code: String = chosen.chars().take_while(char::is_ascii_alphabetic).collect::<String>().to_lowercase();
    if code.len() == 2 { code } else { "en".into() }
}

/// The language a text is written in. An agent of a person who speaks Portuguese often answers in English, and read as
/// Portuguese that is hard to follow. In doubt, the language of the person.
pub fn of(text: &str) -> String {
    let own = code();
    guess(text, &own).map_or(own, str::to_owned)
}

/// The small words of each language say which one it is. Only another language that is clear is told.
fn guess(text: &str, own: &str) -> Option<&'static str> {
    const SMALL: [(&str, &str); 6] = [
        (
            "en",
            "the and is are of to that this with for was it you not have be from will which were has an can i all at by your its they been in on or if when what there here then do",
        ),
        ("pt", "que não uma para com está foi os do da em você mais isso já são é ao na no um de e por eu se ou tem o a as dos das ele"),
        ("es", "el los las una con está que por para es y en del se lo no al pero más ya fue he tu su un de la como son muy"),
        ("fr", "le les des est et une pour dans pas que sur vous je ce du la avec qui sont il au un de en ne plus a été"),
        ("de", "der die und ist das nicht ein eine mit für von auf den zu ich es wird sie im dem auch wurde sind"),
        ("it", "il che di è per una sono non con del la gli ho nel più un le da si anche della stato"),
    ];
    let words: Vec<String> = text.split(|c: char| !c.is_alphabetic()).filter(|word| !word.is_empty()).map(str::to_lowercase).collect();
    let hits = |small: &str| words.iter().filter(|word| small.split(' ').any(|small| small == *word)).count();
    let mine = SMALL.iter().find(|(code, _)| *code == own).map_or(0, |(_, small)| hits(small));
    let mut found: Vec<_> = SMALL.iter().filter(|(code, _)| *code != own).map(|(code, small)| (hits(small), *code)).collect();
    found.sort_unstable();
    let [.., (second, _), (first, code)] = found[..] else { return None };
    // One word in six, or the text is made of names and of code.
    (first >= 3 && first > 2 * mine && first > second && first * 6 >= words.len()).then_some(code)
}

/// What can go wrong, or needs the person, in words for the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Say {
    NotHeard,
    NoMicrophone,
    MicrophoneSilent,
    LidClosed,
    MicrophoneStopped,
    NoSpeaker,
    NoSpeechModel,
    TooManyCalls,
    ChatClosed,
    ChatInList,
    ChatTaken,
    ChatGone,
    ProgramMissing,
    ProgramBroken,
    OrcaClosed,
    ChatReloaded,
    StoppedInChat,
    NotTaken,
    NoHooks,
    WaitingInOrca,
    WaitingInChat,
    RestInChat,
    SpeechLate,
    KeyTaken,
    Broke,
    AgentSpent,
    AgentLogin,
    AgentDown,
    AgentFull,
    AgentFailed,
    Held,
    HeldInBox,
    Halted,
}

impl Say {
    const ALL: [Say; 33] = [
        Say::NotHeard,
        Say::NoMicrophone,
        Say::MicrophoneSilent,
        Say::LidClosed,
        Say::MicrophoneStopped,
        Say::NoSpeaker,
        Say::NoSpeechModel,
        Say::TooManyCalls,
        Say::ChatClosed,
        Say::ChatInList,
        Say::ChatTaken,
        Say::ChatGone,
        Say::ProgramMissing,
        Say::ProgramBroken,
        Say::OrcaClosed,
        Say::ChatReloaded,
        Say::StoppedInChat,
        Say::NotTaken,
        Say::NoHooks,
        Say::WaitingInOrca,
        Say::WaitingInChat,
        Say::RestInChat,
        Say::SpeechLate,
        Say::KeyTaken,
        Say::Broke,
        Say::AgentSpent,
        Say::AgentLogin,
        Say::AgentDown,
        Say::AgentFull,
        Say::AgentFailed,
        Say::Held,
        Say::HeldInBox,
        Say::Halted,
    ];

    /// What the text of an error means: one of these, or a word of Claude Code, or of our part in it, for why it did not answer.
    pub fn told(text: &str) -> Option<Self> {
        Some(match text {
            "rate_limit" | "billing_error" => Say::AgentSpent,
            "authentication_failed" | "oauth_org_not_allowed" | "account_on_hold" | "verification_required" | "cloud_credential_error" => Say::AgentLogin,
            "server_error" | "overloaded" => Say::AgentDown,
            "prompt_too_long" => Say::AgentFull,
            "invalid_request" | "model_not_found" | "max_output_tokens" | "unknown" | "refusal" | "error" => Say::AgentFailed,
            "aborted" => Say::StoppedInChat,
            "held" => Say::Held,
            "held_in_box" => Say::HeldInBox,
            "halted" => Say::Halted,
            _ => return Self::ALL.into_iter().find(|say| say.both().contains(&text)),
        })
    }

    pub fn text(self) -> &'static str {
        self.both()[usize::from(code() == "pt")]
    }

    fn both(self) -> [&'static str; 2] {
        match self {
            Say::NotHeard => ["I did not hear your voice. Try again.", "Não ouvi sua voz. Tente de novo."],
            Say::NoMicrophone => ["No microphone was found.", "Nenhum microfone foi encontrado."],
            Say::MicrophoneSilent => [
                "The microphone gave no sound. Check the microphone permission in the system settings.",
                "O microfone não captou nada. Veja a permissão de microfone nos ajustes do sistema.",
            ],
            Say::LidClosed => [
                "The microphone of this Mac does not work with the lid closed. Open it, or connect another one.",
                "O microfone deste Mac não funciona com a tampa fechada. Abra a tampa ou ligue outro microfone.",
            ],
            Say::MicrophoneStopped => ["The microphone stopped. Try again.", "O microfone parou. Tente de novo."],
            Say::NoSpeaker => ["The speaker did not open. The answer is in the chat.", "A saída de som não abriu. A resposta está no chat."],
            Say::NoSpeechModel => ["The speech model is not on this computer.", "O modelo que transcreve a fala não está neste computador."],
            Say::TooManyCalls => ["Too many calls in a row. I turned off calling by name.", "Muitas falas seguidas. Desliguei a opção Chamar pelo nome."],
            Say::ChatClosed => ["This chat is closed, or Clarim is not on in it.", "Este chat está fechado, ou o Clarim não está ligado nele."],
            Say::ChatGone => ["This conversation no longer exists. Choose another one for me.", "Esta conversa não existe mais. Escolha outra para mim."],
            Say::ProgramMissing => ["I did not find the program of this chat on this computer.", "Não encontrei neste computador o programa deste chat."],
            Say::ProgramBroken => [
                "The program of this chat did not open. Try to open it in the terminal, or update it.",
                "O programa deste chat não abriu. Tente abrir no terminal ou atualize o programa.",
            ],
            Say::OrcaClosed => ["Orca is closed. Open it and try again.", "O Orca está fechado. Abra e tente de novo."],
            Say::ChatTaken => [
                "This chat is open in a program that takes no messages from outside. Quit that program and try again.",
                "Este chat está aberto em um programa que não aceita mensagem de fora. Encerre esse programa e tente de novo.",
            ],
            Say::ChatInList => [
                "This chat went to the list of sessions of Claude Code. Open it in the terminal and write something there, and I hear you again.",
                "Este chat foi para a lista de sessões do Claude Code. Abra ele no terminal e escreva algo, e eu volto a ouvir você.",
            ],
            Say::ChatReloaded => ["The chat reloaded in the middle. The answer is written there.", "O chat recarregou no meio. A resposta está escrita lá."],
            Say::StoppedInChat => ["The answer was stopped in the chat.", "A resposta foi interrompida no chat."],
            Say::NotTaken => {
                ["I could not confirm that the chat took what you said. Look there.", "Não consegui confirmar que o chat recebeu o que você disse. Olhe lá."]
            }
            Say::NoHooks => [
                "Clarim could not hear this chat: the hooks of Claude Code are turned off or did not run.",
                "O Clarim não conseguiu ouvir este chat: os hooks do Claude Code estão desligados ou não rodaram.",
            ],
            Say::WaitingInOrca => [
                "I am waiting for you in Orca. I need an answer or a permission to go on.",
                "Estou esperando você no Orca. Preciso de uma resposta ou permissão para continuar.",
            ],
            Say::WaitingInChat => [
                "I am waiting for you in the chat. I need an answer or a permission to go on.",
                "Estou esperando você no chat. Preciso de uma resposta ou permissão para continuar.",
            ],
            Say::RestInChat => ["The rest is in the chat.", "O resto está no chat."],
            Say::SpeechLate => ["I could not write down what you said. Try again.", "Não consegui transcrever o que você disse. Tente de novo."],
            Say::KeyTaken => {
                ["Another program uses the key of this agent. Tap the face to talk.", "Outro programa usa a tecla deste agente. Toque no rosto para falar."]
            }
            Say::Broke => ["Something failed in Clarim. The record is in clarim.log.", "Algo falhou no Clarim. O registro está em clarim.log."],
            Say::AgentSpent => {
                ["My usage limit or credit ran out. The details are in the chat.", "Meu limite de uso ou meu crédito acabou. Os detalhes estão no chat."]
            }
            Say::AgentLogin => {
                ["I need you to sign in again. The details are in the chat.", "Preciso que você entre na conta de novo. Os detalhes estão no chat."]
            }
            Say::AgentDown => ["The service I use failed. Try again in a moment.", "O serviço que eu uso falhou. Tente de novo daqui a pouco."],
            Say::AgentFull => [
                "This conversation is too long for me. Clear part of it or start another one in the chat.",
                "Esta conversa ficou longa demais para mim. Limpe uma parte ou comece outra no chat.",
            ],
            Say::AgentFailed => ["I could not answer because of an error. Look at the chat.", "Não consegui responder por causa de um erro. Veja o chat."],
            Say::Held => [
                "This chat is stopped. Send any message in it and I will hear you again.",
                "Este chat está parado. Mande uma mensagem nele e eu volto a ouvir.",
            ],
            Say::HeldInBox => [
                "This chat is stopped. Your words are in its text box. Press Enter there to go on.",
                "Este chat está parado. Sua fala está no campo de texto dele. Aperte Enter lá para continuar.",
            ],
            Say::Halted => ["The person stopped that chat. Only they can start it again.", "A pessoa parou aquele chat. Só ela pode continuar."],
        }
    }
}

/// As an error, it is in English: agents and the log read it.
impl fmt::Display for Say {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.both()[0])
    }
}

impl std::error::Error for Say {}

/// An error in words for the screen.
pub fn shown(error: &anyhow::Error) -> String {
    crate::log::write(&format!("error: {error:#}"));
    match error.downcast_ref::<Say>() {
        Some(say) => say.text().into(),
        None => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_language_is_only_told_when_it_is_clear() {
        for (text, own, other) in [
            ("The background agent finished and replied \"banana 42\". It is in the report.", "pt", Some("en")),
            ("All 88 tests pass, and the build is ready for you to try.", "pt", Some("en")),
            ("Os testes passaram, e a versão está pronta para você.", "en", Some("pt")),
            ("Los tests pasaron y la versión está lista para el usuario.", "en", Some("es")),
            ("Rodei o build e o deploy: the tests are green, mas o lint falhou.", "pt", None),
            ("Pronto.", "en", None),
            ("Done.", "pt", None),
            ("npm install, cargo build, git push", "pt", None),
            ("Li o arquivo e a função `is_the_end_of_it` está certa.", "pt", None),
            ("O livro \"The Art of the Deal\" é de 1987.", "pt", None),
            ("", "pt", None),
        ] {
            assert_eq!(guess(text, own), other, "{text}");
        }
    }

    #[test]
    fn every_text_exists_in_both_languages() {
        for say in Say::ALL {
            assert_eq!(Say::told(say.text()), Some(say));
            let [english, portuguese] = say.both();
            assert!(english != portuguese && english.ends_with('.') && portuguese.ends_with('.'));
        }
    }
}
