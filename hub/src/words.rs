//! What a person says for what is written: signs, addresses and short forms, and then the numbers. The engines of this
//! computer read them wrong.
use regex::{Captures, Regex};
use std::sync::LazyLock;

pub fn in_language(text: &str, language: &str) -> String {
    match language {
        "pt" => names(&crate::numbers::in_words(&signs(text, true), true)),
        "en" => crate::numbers::in_words(&signs(text, false), false),
        _ => text.to_owned(),
    }
}

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("the pattern is right")
}

static PATH: LazyLock<Regex> = LazyLock::new(|| pattern(r"(^|[\s(])(?:[~.]{0,2}/)?(?:[\w-]+/)+([\w-]+(?:\.[\w-]+)*\.[A-Za-z]\w{0,4})\b"));
static DOTTED: LazyLock<Regex> = LazyLock::new(|| pattern(r"[\p{L}\d_-]{2,}(?:\.\p{Ll}[\p{L}\d_-]*)+"));
static ARROW: LazyLock<Regex> = LazyLock::new(|| pattern(r"\s*(?:→|->|=>)\s*"));
static SHARE: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(\d{1,3})/(\d{1,3})\b(/?)"));
static SIGN: LazyLock<Regex> = LazyLock::new(|| pattern(r"(^|\s)([+=]\s|(?:[<>≤≥]=?\s?|[#+])(\d))"));
static PER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"([\p{L}\d])/(segundo|minuto|hora|dia|semana|mês|ano|pessoa|usuário|second|minute|hour|day|week|month|year|user|min|s|h)\b"));
/// The name of a commit, or of anything else that a program made up.
static CODE: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(commit\s+)?([0-9a-f]{7,40}(?:-[0-9a-f]{4,12}){0,4})\b"));
/// `BR123456789BR` and `RTX5090`.
static MODEL: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b([A-Z]{1,4})(\d{3,})([A-Z]{0,3})\b"));
static LINE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(\w\.(?:rs|tsx?|jsx?|py|css?|html|json|md|c|cpp|h|go|java|rb|php|sh|sql|toml|ya?ml|txt|vue|razor|swift|kt)):(\d+)(?::\d+)?\b"));
static HIDDEN: LazyLock<Regex> = LazyLock::new(|| pattern(r"(^|[\s(])\.(\p{Ll}[\w-]+)"));
static KEYS: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(Ctrl|Control|Cmd|Command|Alt|Option|Shift)\s?\+\s?(\w+)"));
static SHORT: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(?:Dra\.|Dr\.|[Ee]x\.:|[Oo]bs\.:|[Nn]º)"));

fn signs(text: &str, pt: bool) -> String {
    let text = CODE.replace_all(text, |c: &Captures| match c.get(1) {
        // Only digits is a number, and only letters can be a word.
        _ if !c[2].contains(|c: char| c.is_ascii_digit()) || !c[2].contains(|c: char| c.is_ascii_lowercase()) => c[0].to_owned(),
        Some(commit) => commit.as_str().trim_end().to_owned(),
        None => if pt { "código" } else { "code" }.to_owned(),
    });
    let text = MODEL.replace_all(&text, |c: &Captures| format!("{} {} {}", &c[1], &c[2], &c[3]).trim_end().to_owned());
    let text = PATH.replace_all(&text, "$1$2");
    let text = LINE.replace_all(&text, if pt { "$1, linha $2" } else { "$1, line $2" });
    let dot = if pt { " ponto " } else { " dot " };
    let text = DOTTED.replace_all(&text, |c: &Captures| c[0].replace('.', dot));
    let text = HIDDEN.replace_all(&text, |c: &Captures| format!("{}{} {}", &c[1], dot.trim(), &c[2]));
    let text = KEYS.replace_all(&text, |c: &Captures| {
        let key = match &c[1] {
            "Ctrl" => "Control",
            "Cmd" => "Command",
            other => other,
        };
        let one = c[2].chars().next().filter(|_| pt && c[2].len() == 1).and_then(letter);
        format!("{key} {}", one.unwrap_or(&c[2]))
    });
    let text = text.replace('@', if pt { " arroba " } else { " at " });
    let text = ARROW.replace_all(&text, ", ");
    let text = PER.replace_all(&text, if pt { "$1 por $2" } else { "$1 per $2" });
    let text = SIGN.replace_all(&text, |c: &Captures| {
        let sign = c[2].trim_end_matches(|c: char| c.is_ascii_digit()).trim();
        let words = match (sign, pt) {
            ("+", true) => "mais",
            ("+", false) => "plus",
            ("=", true) => "igual a",
            ("=", false) => "equals",
            ("<", true) => "menos de",
            ("<", false) => "less than",
            (">", true) => "mais de",
            (">", false) => "more than",
            ("#", true) => "número",
            ("#", false) => "number",
            ("≤" | "<=", true) => "no máximo",
            ("≤" | "<=", false) => "at most",
            (_, true) => "pelo menos",
            (_, false) => "at least",
        };
        format!("{}{words} {}", &c[1], c.get(3).map_or("", |digit| digit.as_str()))
    });
    if !pt {
        return text.into_owned();
    }
    // `25/12` is a day, and `7/10` is a part of something.
    let text = SHARE.replace_all(&text, |c: &Captures| match (&c[1], &c[2], &c[3]) {
        (_, _, "/") => c[0].to_owned(),
        (part, whole, _) if part.len() == 2 && whole.len() == 2 => c[0].to_owned(),
        ("24", "7", _) => "24 por 7".to_owned(),
        (part, whole, _) => format!("{part} de {whole}"),
    });
    let text = SHORT.replace_all(&text, |c: &Captures| match c[0].to_lowercase().as_str() {
        "dra." => "Doutora",
        "dr." => "Doutor",
        "ex.:" => "por exemplo,",
        "obs.:" => "observação:",
        _ => "número",
    });
    text.into_owned()
}

/// How Portuguese says the names of letters. The voices of this computer guess, and `MCP` becomes `NCP`.
fn letter(c: char) -> Option<&'static str> {
    let names = "á bê cê dê é éfe gê agá í jota cá éle eme ene ó pê quê érre ésse tê u vê dáblio xis ípsilon zê";
    names.split(' ').nth((c.to_ascii_lowercase() as usize).checked_sub('a' as usize)?)
}

static ACRONYM: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b([A-Z]{2,})(s?)\b"));
static LOAN: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"\b(?:[Cc]ommits?|[Gg]it|[Gg]it[Hh]ub|main|[Rr]eadme|localhost|npm|npx|pnpm|ssh|https?|html|css|sql|pdf|mcp|cli|url|vps|rs|ts|tsx|cs|md|sh)\b")
});

/// Short names letter by letter, and the words of programmers written as they sound. Each one was said by the voices of
/// this computer and heard back, as in the test `what_is_said_is_heard`.
fn names(text: &str) -> String {
    let spell = |short: &str| short.chars().filter_map(letter).collect::<Vec<_>>().join(" ");
    let text = text.replace('_', " ");
    let text = ACRONYM.replace_all(&text, |c: &Captures| {
        let (short, many) = (&c[1], &c[2]);
        match short {
            "IA" => "í á".into(),
            "TI" => format!("tê-í{many}"),
            "UI" => format!("u-í{many}"),
            "CLI" | "URL" | "USB" | "CPU" | "GPU" => spell(short) + many,
            // The century, and who plays the music.
            "XX" | "XV" | "DJ" => c[0].to_owned(),
            _ if short.len() > 5 => c[0].to_lowercase(),
            _ if !short.contains(['A', 'E', 'I', 'O', 'U']) => spell(short) + many,
            _ => c[0].to_owned(),
        }
    });
    let text = LOAN.replace_all(&text, |c: &Captures| match c[0].to_lowercase().as_str() {
        "commit" => "cômmiti".into(),
        "commits" => "cômmitis".into(),
        "git" => "guíti".into(),
        "github" => "guite rábi".into(),
        "main" => "mêine".into(),
        "readme" => "ridmí".into(),
        "localhost" => "local rôust".into(),
        short => spell(short),
    });
    text.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_and_addresses_are_read_as_a_person_does() {
        for (written, read) in [
            ("O arquivo hub/src/local.rs mudou, e ~/projetos/docs/PLANO.md também.", "O arquivo local ponto rs mudou, e PLANO ponto md também."),
            ("Está em exemplo.com.br/loja.", "Está em exemplo ponto com ponto br/loja."),
            ("Mande para suporte@exemplo.com.br hoje.", "Mande para suporte arroba exemplo ponto com ponto br hoje."),
            ("Foi de A → B, com 5 + 3 = 8.", "Foi de A, B, com 5 mais 3 igual a 8."),
            ("Leva <30 s, ou >= 2 dias. Veja #123.", "Leva menos de 30 s, ou pelo menos 2 dias. Veja número 123."),
            ("Nota 7/10 em 25/12 e em 1/2/2026.", "Nota 7 de 10 em 25/12 e em 1/2/2026."),
            ("Ligue +55 43, subiu +5% e C++.", "Ligue mais 55 43, subiu mais 5% e C++."),
            ("A Dra. Ana, ex.: hoje.", "A Doutora Ana, por exemplo, hoje."),
            ("São R$ 10/mês, 40 GB/dia e e/ou.", "São R$ 10 por mês, 40 GB por dia e e/ou."),
            ("Fim. Custa 3.500. E/ou C++, 10.000km e/ou nada.", "Fim. Custa 3.500. E/ou C++, 10.000km e/ou nada."),
        ] {
            assert_eq!(signs(written, true), read);
        }
        for (written, read) in [
            ("O commit 1f32a07 subiu, e o 573373a9-8bd6-473d-a8a2-493d6fe64843 não.", "O commit subiu, e o código não."),
            ("Em 25122026 a fachada e a decada 1234567.", "Em 25122026 a fachada e a decada 1234567."),
            ("Veja hub/src/voice.rs:261 e exemplo.com:8080.", "Veja voice ponto rs, linha 261 e exemplo ponto com:8080."),
            ("O .env e o .env.local, etc. e tal.", "O ponto env e o ponto env ponto local, etc. e tal."),
            ("Aperte Ctrl+C ou Alt+1, C++.", "Aperte Control cê ou Alt 1, C++."),
        ] {
            assert_eq!(signs(written, true), read);
        }
        assert_eq!(signs("At 9 a.m., see src/main.rs: 2 + 2.", false), "At 9 a.m., see main dot rs: 2 plus 2.");
    }

    #[test]
    fn short_names_are_said_letter_by_letter() {
        for (written, read) in [
            ("O MCP e a CLI, dois PRs e o HTTPS.", "O eme cê pê e a cê éle í, dois pê érres e o agá tê tê pê ésse."),
            ("A API, o JSON e a RAM ficam.", "A API, o JSON e a RAM ficam."),
            ("Fiz commit na main do GitHub, URGENTE.", "Fiz cômmiti na mêine do guite rábi, urgente."),
            ("O remain e o digital não mudam. Século XX.", "O remain e o digital não mudam. Século XX."),
            ("O README fala de DATABASE_URL.", "O ridmí fala de database u érre éle."),
            ("O BR123456789BR e o H264.", "O bê érre um dois três, quatro cinco seis, sete oito nove bê érre e o H duzentos e sessenta e quatro."),
            ("Rode npm install no main.rs.", "Rode ene pê eme install no mêine ponto érre ésse."),
        ] {
            assert_eq!(in_language(written, "pt"), read);
        }
        assert_eq!(in_language("The MCP and npm.", "en"), "The MCP and npm.");
    }
}
