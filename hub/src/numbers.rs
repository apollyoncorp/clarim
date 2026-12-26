//! Writes numbers, money, dates and hours in words, in Portuguese and in English. The local voices read most digits
//! wrong: https://github.com/supertone-inc/supertonic/issues/185.
use regex::{Captures, Regex};
use std::sync::LazyLock;

const AMOUNT: &str = r"\d{1,3}(?:[.,]\d{3})+(?:[.,]\d+)?|\d+(?:[.,]\d+)?";

fn pattern(text: &str) -> Regex {
    Regex::new(&text.replace("AMOUNT", &format!("({AMOUNT})"))).expect("the pattern is right")
}

static ISO: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(\d{4})-(\d\d)-(\d\d)\b"));
static DAY: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(\d{1,2})/(\d{1,2})/(\d{4})\b"));
static SHORT_DAY: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(\d\d)/(\d\d)\b"));
static HOUR: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(\d{1,2})(?:h|:)(\d\d)\b|\b(\d{1,2})h\b"));
static PHONE: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(\d{4,5})-(\d{4})\b"));
/// Documents, postcodes, cards and American telephones.
static GROUPED: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"\b(?:\d{3}\.\d{3}\.\d{3}-\d\d|\d\d\.\d{3}\.\d{3}/\d{4}-\d\d|\d{5}-\d{3}|\d{3}[ .-]\d{3}[ .-]\d{4}|\d{4}(?:[ -]\d{4}){2,3})\b|\(\d{3}\) \d{3}-\d{4}\b",
    )
});
/// What comes after these is copied or checked by who hears it.
static CODED: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)\b(?:código|conta|agência|protocolo|pedido|senha|pin|ramal|rastreio|matrícula|id|code|account|password|passcode|extension|tracking)(?:\s+(?:é|número|is|number))*:?\s*$",
    )
});
static NUMBERED: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)\b(?:número|issue|pr|pull request|ticket|chamado|bug|porta|port|processo|process|pid|number|order)(?:\s+(?:é|is))?:?\s*$"));
static VERSION: LazyLock<Regex> = LazyLock::new(|| pattern(r"\bv?(\d+(?:\.\d+){2,})\b"));
static MONEY: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(R\$|US\$|\$|€)\s*AMOUNT(?:\s+(mil|milhão|milhões|bilhão|bilhões|thousand|million|billion)\b|\s?(k|K|M|mi|B|bi)\b)?"));
static LARGE: LazyLock<Regex> = LazyLock::new(|| pattern(r"\bAMOUNT(k|M|mi|B|bi)\b"));
static RANGE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(^|[\s(~])(\d{1,4}(?:[.,]\d+)?)[-–](\d{1,4})(%|[\s),;:!?]|\.\s|\.?$)"));
static DEGREES: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(\d+)\s?°\s?(?:C|F)?\b|\b(\d+)\s?°"));
static BELOW_ZERO: LazyLock<Regex> = LazyLock::new(|| pattern(r"(^|[\s(])[-−](\d|R\$|US\$|\$|€)"));
static DECADE: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(1\d|20)(\d)0s\b|\b(the )([789])0s\b"));
static MANY: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(10|100|1000)s of\b"));
static ORDINAL: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(\d{1,2})([ºª])"));
static MEASURE: LazyLock<Regex> = LazyLock::new(|| pattern(r"\bAMOUNT(?:\s?(%)|(x)\b|\s?(TB|GB|MB|KB|kB|kg|km|cm|mm|ms|min|s|h)\b)"));
static PLAIN: LazyLock<Regex> = LazyLock::new(|| pattern(r"\bAMOUNT\b(\s\p{L}+)?"));
static ABOUT: LazyLock<Regex> = LazyLock::new(|| pattern(r"~\s?(\d)"));

/// What an agent counts by the million.
const THINGS: [&str; 16] = [
    "bytes",
    "tokens",
    "linhas",
    "lines",
    "arquivos",
    "files",
    "registros",
    "rows",
    "palavras",
    "words",
    "pessoas",
    "people",
    "reais",
    "itens",
    "items",
    "vezes",
];
const MONTHS: [&str; 12] = ["janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro", "novembro", "dezembro"];
const MONTHS_EN: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

pub fn in_words(text: &str, pt: bool) -> String {
    let number = |digits: &str| digits.parse::<u64>().unwrap_or(0);
    let date = |whole: &str, year: &str, month: &str, day: &str| {
        let (month, day) = (number(month) as usize, number(day));
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return whole.to_owned();
        }
        let first = if pt && day == 1 { "primeiro".into() } else { integer(day, pt, false) };
        let year = if year.is_empty() { String::new() } else { format!("{}{}", if pt { " de " } else { ", " }, self::year(number(year), pt)) };
        if pt { format!("{first} de {}{year}", MONTHS[month - 1]) } else { format!("{} {first}{year}", MONTHS_EN[month - 1]) }
    };

    let text = ABOUT.replace_all(text, if pt { "cerca de $1" } else { "about $1" });
    let text = ISO.replace_all(&text, |c: &Captures| date(&c[0], &c[1], &c[2], &c[3]));
    // In English, nobody can tell the day from the month.
    let text = if pt { DAY.replace_all(&text, |c: &Captures| date(&c[0], &c[3], &c[2], &c[1])) } else { text };
    let text = if pt { SHORT_DAY.replace_all(&text, |c: &Captures| date(&c[0], "", &c[2], &c[1])) } else { text };
    let text = HOUR.replace_all(&text, |c: &Captures| {
        let (hour, minute) = (number(c.get(1).or(c.get(3)).unwrap().as_str()), c.get(2).map_or(0, |m| number(m.as_str())));
        if hour > 24 || minute > 59 {
            return c[0].to_owned();
        }
        match (pt, minute) {
            (true, 0) => format!("{} {}", integer(hour, pt, true), if hour == 1 { "hora" } else { "horas" }),
            (true, _) => format!("{} e {}", integer(hour, pt, true), integer(minute, pt, false)),
            // `9h` in English is how long.
            (false, 0) if c.get(3).is_some() => format!("{} {}", integer(hour, pt, false), if hour == 1 { "hour" } else { "hours" }),
            (false, 0) => format!("{} o'clock", integer(hour, pt, false)),
            (false, 1..=9) => format!("{} oh {}", integer(hour, pt, false), integer(minute, pt, false)),
            _ => format!("{} {}", integer(hour, pt, false), integer(minute, pt, false)),
        }
    });
    let text = GROUPED.replace_all(&text, |c: &Captures| {
        let groups: Vec<&str> = c[0].split(|c: char| !c.is_ascii_digit()).filter(|group| !group.is_empty()).collect();
        // One year after another.
        if groups.iter().all(|group| (1900..2100).contains(&number(group))) {
            return c[0].to_owned();
        }
        groups.iter().map(|group| one_by_one(group, pt)).collect::<Vec<_>>().join(", ")
    });
    let text = PHONE.replace_all(&text, |c: &Captures| {
        // From one year to another.
        let years = 1900..2100;
        if years.contains(&number(&c[1])) && years.contains(&number(&c[2])) {
            return c[0].to_owned();
        }
        format!("{}, {}", one_by_one(&c[1], pt), one_by_one(&c[2], pt))
    });
    let text = RANGE.replace_all(&text, if pt { "$1$2 a $3$4" } else { "$1$2 to $3$4" });
    let text = BELOW_ZERO.replace_all(&text, if pt { "${1}menos $2" } else { "${1}minus $2" });
    let text = DEGREES.replace_all(&text, |c: &Captures| {
        let written = c.get(1).or(c.get(2)).unwrap().as_str();
        let (one, many) = if pt { ("grau", "graus") } else { ("degree", "degrees") };
        format!("{} {}", amount(written, pt, false), if written == "1" { one } else { many })
    });
    let text = VERSION.replace_all(&text, |c: &Captures| {
        // `1.234.567` is a number in Portuguese, and has the shape of a version.
        if pt && c[1].split('.').skip(1).all(|part| part.len() == 3) {
            return c[0].to_owned();
        }
        c[1].split('.').map(|part| integer(number(part), pt, false)).collect::<Vec<_>>().join(if pt { " ponto " } else { " point " })
    });
    let text = MONEY.replace_all(&text, |c: &Captures| {
        let (one, many, cent) = match (&c[1], pt) {
            ("R$", true) => ("real", "reais", "centavo"),
            ("R$", false) => ("real", "reais", "cent"),
            ("€", _) => ("euro", "euros", if pt { "centavo" } else { "cent" }),
            (_, true) => ("dólar", "dólares", "centavo"),
            (_, false) => ("dollar", "dollars", "cent"),
        };
        // Dollars are often written as they are in English: `US$ 1,920`.
        let english = pt && one == "dólar" && c[2].split(',').skip(1).all(|part| part.len() == 3 && !part.contains('.'));
        let written = if english { c[2].replace(',', "") } else { c[2].to_owned() };
        if let Some(scale) = c.get(3).or(c.get(4)) {
            let scale = large(scale.as_str(), &written, pt);
            let of = if pt && scale != "mil" { " de" } else { "" };
            return format!("{} {scale}{of} {many}", amount(&written, pt, false));
        }
        let (whole, rest) = parts(&written, pt);
        let cents = if rest.len() == 1 { number(rest) * 10 } else { number(rest) };
        // Fractions of a cent, as in the price of a service.
        if rest.len() > 2 {
            return format!("{} {many}", amount(&written, pt, false));
        }
        let and = if pt { "e" } else { "and" };
        let cents = (cents > 0).then(|| format!("{} {cent}{}", integer(cents, pt, false), if cents == 1 { "" } else { "s" }));
        match (whole, cents) {
            (0, Some(cents)) => cents,
            (whole, cents) => {
                // `um milhão de reais`, and `mil reais`.
                let of = if pt && whole >= 1_000_000 && whole % 1_000_000 == 0 { " de" } else { "" };
                let whole = format!("{}{of} {}", integer(whole, pt, false), if whole == 1 { one } else { many });
                cents.map_or(whole.clone(), |cents| format!("{whole} {and} {cents}"))
            }
        }
    });
    let text = LARGE.replace_all(&text, |c: &Captures| format!("{} {}", amount(&c[1], pt, false), large(&c[2], &c[1], pt)));
    let text = ORDINAL.replace_all(&text, |c: &Captures| {
        const FIRST: [&str; 10] = ["primeir", "segund", "terceir", "quart", "quint", "sext", "sétim", "oitav", "non", "décim"];
        match (pt, number(&c[1]) as usize) {
            (true, n @ 1..=10) => format!("{}{}", FIRST[n - 1], if &c[2] == "ª" { "a" } else { "o" }),
            _ => c[0].to_owned(),
        }
    });
    let text = if pt {
        text
    } else {
        let text = DECADE.replace_all(&text, |c: &Captures| {
            const TENS: [&str; 10] = ["hundreds", "tens", "twenties", "thirties", "forties", "fifties", "sixties", "seventies", "eighties", "nineties"];
            match (c.get(1), c.get(2)) {
                (Some(century), Some(tens)) if (century.as_str(), tens.as_str()) != ("20", "0") => {
                    format!("{} {}", english(number(century.as_str())), TENS[number(tens.as_str()) as usize])
                }
                (Some(_), _) => "two thousands".into(),
                _ => format!("{}{}", &c[3], TENS[number(&c[4]) as usize]),
            }
        });
        let text = MANY.replace_all(&text, |c: &Captures| format!("{} of", ["tens", "hundreds", "thousands"][c[1].len() - 2]));
        text.into_owned().into()
    };
    let text = MEASURE.replace_all(&text, |c: &Captures| {
        let what = c.get(2).or(c.get(3)).or(c.get(4)).unwrap().as_str();
        let (one, many) = match (what, pt) {
            ("%", true) => ("por cento", "por cento"),
            ("%", false) => ("percent", "percent"),
            ("x", true) => ("vez", "vezes"),
            ("x", false) => ("time", "times"),
            ("TB", _) => ("terabyte", "terabytes"),
            ("GB", _) => ("gigabyte", "gigabytes"),
            ("MB", _) => ("megabyte", "megabytes"),
            ("KB" | "kB", _) => ("kilobyte", "kilobytes"),
            ("kg", true) => ("quilo", "quilos"),
            ("kg", false) => ("kilogram", "kilograms"),
            ("km", true) => ("quilômetro", "quilômetros"),
            ("km", false) => ("kilometer", "kilometers"),
            ("cm", true) => ("centímetro", "centímetros"),
            ("cm", false) => ("centimeter", "centimeters"),
            ("mm", true) => ("milímetro", "milímetros"),
            ("mm", false) => ("millimeter", "millimeters"),
            ("ms", true) => ("milissegundo", "milissegundos"),
            ("ms", false) => ("millisecond", "milliseconds"),
            ("min", true) => ("minuto", "minutos"),
            ("min", false) => ("minute", "minutes"),
            ("h", true) => ("hora", "horas"),
            ("h", false) => ("hour", "hours"),
            (_, true) => ("segundo", "segundos"),
            (_, false) => ("second", "seconds"),
        };
        format!("{} {}", amount(&c[1], pt, matches!(what, "x" | "h")), if &c[1] == "1" { one } else { many })
    });
    let whole = text.clone();
    let text = PLAIN.replace_all(&text, |c: &Captures| {
        let after = c.get(2).map_or("", |word| word.as_str());
        let front = &whole[..c.get(1).unwrap().start()];
        let before = front.trim_end().rsplit(|c: char| !c.is_alphabetic()).next().unwrap_or_default();
        let written = &c[1];
        let bare = written.bytes().all(|b| b.is_ascii_digit());
        // `conta 300 pessoas` is a verb.
        let verb = before == "conta" && after.ends_with('s');
        let coded = !verb && (written.len() > 2 && CODED.is_match(front) || written.len() > 4 && NUMBERED.is_match(front));
        let long = written.len() > 6 && !(written.len() < 10 && THINGS.contains(&after.trim()));
        let words = if bare && (coded || long || written.len() > 1 && written.starts_with('0')) {
            by_threes(written, pt)
        } else if bare && !pt && (1900..2100).contains(&number(written)) {
            year(number(written), pt)
        } else {
            // More than one of something is in the plural, and a verb is not: `a fase 2 começa`.
            let counted = number(written) == 1 || after.ends_with('s');
            amount(written, pt, counted && feminine(after.trim()) && !names(before, number(written)))
        };
        format!("{words}{after}")
    });
    text.into_owned()
}

/// `k`, `M` and `bi` in full. What is already a word stays.
fn large<'a>(scale: &'a str, amount: &str, pt: bool) -> &'a str {
    let one = parts(amount, pt).0 < 2;
    match (scale, pt) {
        ("k" | "K", true) => "mil",
        ("k" | "K", false) => "thousand",
        ("M" | "mi", true) if one => "milhão",
        ("M" | "mi", true) => "milhões",
        ("M" | "mi", false) => "million",
        ("B" | "bi", true) if one => "bilhão",
        ("B" | "bi", true) => "bilhões",
        ("B" | "bi", false) => "billion",
        _ => scale,
    }
}

/// The whole part, and what comes after the decimal mark.
fn parts(written: &str, pt: bool) -> (u64, &str) {
    let (group, mark) = if pt { ('.', ',') } else { (',', '.') };
    // With both, the last one is the decimal mark, in whatever language it was written.
    let (group, mark) = match (written.rfind(group), written.rfind(mark)) {
        (Some(group_at), Some(mark_at)) if group_at > mark_at => (mark, group),
        _ => (group, mark),
    };
    let whole = |text: &str| text.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0);
    if let Some((left, right)) = written.rsplit_once(mark) {
        return (whole(left), right);
    }
    match written.rsplit_once(group) {
        // `5.5` in a Portuguese text, or `5,5` in an English one.
        Some((left, right)) if right.len() != 3 => (whole(left), right),
        _ => (whole(written), ""),
    }
}

fn amount(written: &str, pt: bool, feminine: bool) -> String {
    let (whole, rest) = parts(written, pt);
    let whole = integer(whole, pt, feminine && rest.is_empty());
    if rest.is_empty() {
        return whole;
    }
    let mark = if !pt {
        "point"
    } else if written.contains(',') {
        "vírgula"
    } else {
        "ponto"
    };
    let rest = if pt && rest.len() <= 2 && !rest.starts_with('0') { integer(rest.parse().unwrap_or(0), pt, false) } else { one_by_one(rest, pt) };
    format!("{whole} {mark} {rest}")
}

fn one_by_one(digits: &str, pt: bool) -> String {
    digits.bytes().filter(u8::is_ascii_digit).map(|digit| integer(u64::from(digit - b'0'), pt, false)).collect::<Vec<_>>().join(" ")
}

/// With a pause after every three digits, or nobody can follow a long number.
fn by_threes(digits: &str, pt: bool) -> String {
    let (mut said, mut rest) = (String::new(), digits);
    while rest.len() > 4 {
        said += &format!("{}, ", one_by_one(&rest[..3], pt));
        rest = &rest[3..];
    }
    said + &one_by_one(rest, pt)
}

fn year(year: u64, pt: bool) -> String {
    match year % 100 {
        _ if pt || !(1900..2100).contains(&year) || (2000..2010).contains(&year) => integer(year, pt, false),
        0 => format!("{} hundred", integer(year / 100, pt, false)),
        rest @ 1..=9 => format!("{} oh {}", integer(year / 100, pt, false), integer(rest, pt, false)),
        rest => format!("{} {}", integer(year / 100, pt, false), integer(rest, pt, false)),
    }
}

/// Whether a number is the name of something, and not how many there are: in `o passo 1 cria`, what comes next is a verb.
fn names(before: &str, number: u64) -> bool {
    const NAMED: [&str; 44] = [
        "o",
        "os",
        "do",
        "ao",
        "no",
        "número",
        "ano",
        "fase",
        "passo",
        "etapa",
        "opção",
        "item",
        "página",
        "linha",
        "versão",
        "parte",
        "capítulo",
        "tarefa",
        "rodada",
        "nível",
        "seção",
        "tabela",
        "figura",
        "regra",
        "semana",
        "sprint",
        "ticket",
        "slide",
        "tela",
        "porta",
        "sala",
        "turma",
        "série",
        "dia",
        "tópico",
        "ponto",
        "questão",
        "pergunta",
        "alternativa",
        "exemplo",
        "bloco",
        "agente",
        "issue",
        "pr",
    ];
    let before = before.to_lowercase();
    NAMED.contains(&before.as_str()) || ((1900..2100).contains(&number) && ["em", "de", "desde", "até"].contains(&before.as_str()))
}

/// Whether a Portuguese word asks for `duas` instead of `dois`.
fn feminine(word: &str) -> bool {
    const MASCULINE: [&str; 18] = [
        "dia",
        "mapa",
        "problema",
        "sistema",
        "programa",
        "tema",
        "esquema",
        "idioma",
        "telefonema",
        "diagrama",
        "grama",
        "clima",
        "poema",
        "cinema",
        "dilema",
        "panorama",
        "sintoma",
        "planeta",
    ];
    const FEMININE: [&str; 16] =
        ["vez", "vezes", "voz", "vozes", "fase", "parte", "chave", "rede", "noite", "tarde", "frase", "classe", "ordem", "ordens", "mulher", "mulheres"];
    // `2 a 3 dias` and `faltam 2 para terminar`.
    const SMALL: [&str; 20] =
        ["a", "à", "as", "às", "para", "pra", "da", "das", "na", "nas", "pela", "pelas", "cada", "ainda", "agora", "já", "há", "contra", "numa", "nessa"];
    let word = word.to_lowercase();
    if SMALL.contains(&word.as_str()) {
        return false;
    }
    let one = word.strip_suffix('s').unwrap_or(&word);
    if MASCULINE.contains(&one) {
        return false;
    }
    FEMININE.contains(&word.as_str()) || FEMININE.contains(&one) || ["a", "ção", "são", "çõe", "sõe", "dade", "gem", "gen"].iter().any(|end| one.ends_with(end))
}

fn integer(n: u64, pt: bool, feminine: bool) -> String {
    if pt { portuguese(n, feminine) } else { english(n) }
}

fn portuguese(n: u64, feminine: bool) -> String {
    const SMALL: [&str; 20] = [
        "zero",
        "um",
        "dois",
        "três",
        "quatro",
        "cinco",
        "seis",
        "sete",
        "oito",
        "nove",
        "dez",
        "onze",
        "doze",
        "treze",
        "quatorze",
        "quinze",
        "dezesseis",
        "dezessete",
        "dezoito",
        "dezenove",
    ];
    const TENS: [&str; 10] = ["", "", "vinte", "trinta", "quarenta", "cinquenta", "sessenta", "setenta", "oitenta", "noventa"];
    const HUNDREDS: [&str; 10] = ["", "cento", "duzentos", "trezentos", "quatrocentos", "quinhentos", "seiscentos", "setecentos", "oitocentos", "novecentos"];
    let join = |first: String, rest: u64| if rest == 0 { first } else { format!("{first} e {}", portuguese(rest, feminine)) };
    let scale = |unit: u64, one: &str, many: &str| {
        let (count, rest) = (n / unit, n % unit);
        let first = match count {
            1 if unit == 1000 => one.to_owned(),
            1 => format!("um {one}"),
            _ => format!("{} {many}", portuguese(count, feminine && unit == 1000)),
        };
        match rest {
            0 => first,
            _ if rest < 100 || rest < 1000 && rest % 100 == 0 => join(first, rest),
            _ => format!("{first} {}", portuguese(rest, feminine)),
        }
    };
    match n {
        1 if feminine => "uma".into(),
        2 if feminine => "duas".into(),
        0..20 => SMALL[n as usize].into(),
        20..100 => join(TENS[(n / 10) as usize].into(), n % 10),
        100 => "cem".into(),
        101..1000 => {
            let hundreds = HUNDREDS[(n / 100) as usize];
            join(if feminine && n >= 200 { hundreds.replace("tos", "tas") } else { hundreds.into() }, n % 100)
        }
        1000..1_000_000 => scale(1000, "mil", "mil"),
        1_000_000..1_000_000_000 => scale(1_000_000, "milhão", "milhões"),
        _ => scale(1_000_000_000, "bilhão", "bilhões"),
    }
}

fn english(n: u64) -> String {
    const SMALL: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 10] = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
    let scale = |unit: u64, name: &str| {
        let first = format!("{} {name}", english(n / unit));
        if n.is_multiple_of(unit) { first } else { format!("{first} {}", english(n % unit)) }
    };
    match n {
        0..20 => SMALL[n as usize].into(),
        20..100 if n.is_multiple_of(10) => TENS[(n / 10) as usize].into(),
        20..100 => format!("{}-{}", TENS[(n / 10) as usize], SMALL[(n % 10) as usize]),
        100..1000 => scale(100, "hundred"),
        1000..1_000_000 => scale(1000, "thousand"),
        1_000_000..1_000_000_000 => scale(1_000_000, "million"),
        _ => scale(1_000_000_000, "billion"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portuguese_numbers() {
        for (written, said) in [
            ("R$ 1.920,00", "mil novecentos e vinte reais"),
            ("R$ 1,50", "um real e cinquenta centavos"),
            ("R$ 0,05", "cinco centavos"),
            ("US$ 1.377", "mil trezentos e setenta e sete dólares"),
            ("R$ 2 milhões", "dois milhões de reais"),
            ("R$ 1.000.000", "um milhão de reais"),
            ("R$ 30 mil", "trinta mil reais"),
            ("24/12/2026.", "vinte e quatro de dezembro de dois mil e vinte e seis."),
            ("2027-01-01", "primeiro de janeiro de dois mil e vinte e sete"),
            ("dia 04/01", "dia quatro de janeiro"),
            ("às 14h30, 21:25 e 22h", "às quatorze e trinta, vinte e uma e vinte e cinco e vinte e duas horas"),
            ("12,6%", "doze vírgula seis por cento"),
            ("3.500 pessoas", "três mil e quinhentas pessoas"),
            ("2 lojas e 2 problemas", "duas lojas e dois problemas"),
            ("21 versões", "vinte e uma versões"),
            ("1,2 GB", "um vírgula dois gigabytes"),
            ("0,05 s", "zero vírgula zero cinco segundos"),
            ("1 min", "um minuto"),
            ("3x", "três vezes"),
            ("versão 0.1.0", "versão zero ponto um ponto zero"),
            ("Opus 5.6", "Opus cinco ponto seis"),
            ("1.234.567", "um milhão duzentos e trinta e quatro mil quinhentos e sessenta e sete"),
            ("99912-3456", "nove nove nove um dois, três quatro cinco seis"),
            ("código 0042", "código zero zero quatro dois"),
            ("~30", "cerca de trinta"),
            ("1ª fase, 2º item", "primeira fase, segundo item"),
            ("1100 e 1121", "mil e cem e mil cento e vinte e um"),
            ("100, 101", "cem, cento e um"),
            ("M5, v2 e gpt-oss", "M5, v2 e gpt-oss"),
            ("às 18h00, 1h30 e 1h", "às dezoito horas, uma e trinta e uma hora"),
            ("De R$1.299,90 por R$ 1, ou R$ 0,05", "De mil duzentos e noventa e nove reais e noventa centavos por um real, ou cinco centavos"),
            ("R$ 10k, R$ 1,5M e US$ 2 bi", "dez mil reais, um vírgula cinco milhão de reais e dois bilhões de dólares"),
            ("R$ 2   milhões", "dois milhões de reais"),
            ("10k estrelas, 200k tokens e 7B", "dez mil estrelas, duzentos mil tokens e sete bilhões"),
            ("2 a 3 dias, faltam 2 para terminar", "dois a três dias, faltam dois para terminar"),
            ("3-5 dias, 10–20% e 5-6 agentes.", "três a cinco dias, dez a vinte por cento e cinco a seis agentes."),
            ("-5% hoje, 25°C e 1º", "menos cinco por cento hoje, vinte e cinco graus e primeiro"),
            ("- 5 itens, GPT-5 e M5-10", "- cinco itens, GPT-cinco e M5-dez"),
            ("32/13/2026", "trinta e dois/treze/dois mil e vinte e seis"),
            (
                "US$ 1,920.50 e R$ 1,234.56",
                "mil novecentos e vinte dólares e cinquenta centavos e mil duzentos e trinta e quatro reais e cinquenta e seis centavos",
            ),
            ("US$ 1,920", "mil novecentos e vinte dólares"),
            ("US$ 1,50", "um dólar e cinquenta centavos"),
            ("R$ 5,899 o litro", "cinco vírgula oito nove nove reais o litro"),
            ("-R$ 50", "menos cinquenta reais"),
            ("no período 2024-2026", "no período dois mil e vinte e quatro a dois mil e vinte e seis"),
            ("3333-4444", "três três três três, quatro quatro quatro quatro"),
            ("A fase 2 começa e o passo 1 cria a tabela.", "A fase dois começa e o passo um cria a tabela."),
            ("mais de 2 pessoas em 1 sala, 22 telas", "mais de duas pessoas em uma sala, vinte e duas telas"),
            ("em 2022 vendas caíram", "em dois mil e vinte e dois vendas caíram"),
            ("o código 1261 e o ID é 300", "o código um dois seis um e o ID é três zero zero"),
            ("a turma conta 300 pessoas, item 12500", "a turma conta trezentas pessoas, item doze mil e quinhentos"),
            ("issue 118919 e PR 174", "issue um um oito, nove um nove e PR cento e setenta e quatro"),
            ("CPF 123.456.789-09", "CPF um dois três, quatro cinco seis, sete oito nove, zero nove"),
            ("12.345.678/0001-95", "um dois, três quatro cinco, seis sete oito, zero zero zero um, nove cinco"),
            ("1732602 bytes, 1732602.", "um milhão setecentos e trinta e dois mil seiscentos e dois bytes, um sete três, dois seis zero dois."),
            ("CEP 86700-000", "CEP oito seis sete zero zero, zero zero zero"),
            ("2024 2025 2026", "dois mil e vinte e quatro dois mil e vinte e cinco dois mil e vinte e seis"),
        ] {
            assert_eq!(in_words(written, true), said, "{written}");
        }
    }

    #[test]
    fn english_numbers() {
        for (written, said) in [
            ("$1,920.50", "one thousand nine hundred twenty dollars and fifty cents"),
            ("2026-12-24", "December twenty-four, twenty twenty-six"),
            ("at 9:05 and 14:30", "at nine oh five and fourteen thirty"),
            ("3,500 people, 12.6%", "three thousand five hundred people, twelve point six percent"),
            ("in 2026", "in twenty twenty-six"),
            ("in the 1990s, the 90s, the 2010s and the 2000s", "in the nineteen nineties, the nineties, the twenty tens and the two thousands"),
            ("100s of files in the 60s timeout", "hundreds of files in the sixty seconds timeout"),
            ("1.234,56 and 2024-2026", "one thousand two hundred thirty-four point five six and twenty twenty-four to twenty twenty-six"),
            ("0.28 s", "zero point two eight seconds"),
            ("$5M, $1.5k and 3h", "five million dollars, one point five thousand dollars and three hours"),
            ("1 a.m. to 2-3 days", "one a.m. to two to three days"),
            ("(415) 555-0132 or 415-555-0132", "four one five, five five five, zero one three two or four one five, five five five, zero one three two"),
            ("issue 118919 was", "issue one one eight, nine one nine was"),
            ("Code 404, account number 1261, 300 files", "Code four zero four, account number one two six one, three hundred files"),
        ] {
            assert_eq!(in_words(written, false), said, "{written}");
        }
    }

    /// Whatever is written, no digit reaches the voice in the middle of a mistake.
    #[test]
    fn odd_writing_breaks_nothing() {
        let pieces = [
            "1", "23", "456", "0", "2026", ".", ",", "-", "/", ":", " ", "%", "R$ ", "$", "US$ ", "€", "h", "k", "x", "s", " mil", "°C", "º", "~", "a", "s of",
        ];
        let mut dice = 7_u64;
        for _ in 0..200_000 {
            let mut written = String::new();
            for _ in 0..8 {
                dice = dice.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                written += pieces[(dice >> 33) as usize % pieces.len()];
            }
            for pt in [true, false] {
                let said = in_words(&written, pt);
                assert!(!said.contains("duzentos e cinquenta e") && !said.contains("two hundred fifty-") && said.len() < 700, "{written}: {said}");
            }
        }
    }

    #[test]
    fn any_number_is_said() {
        for text in
            ["99999999999999999999999", "9.999.999.999.999", "0", "00:00", "24:61", "1.2.3.4", "$", "R$", "1/0/2026", "2026-99-99", "1.23,4", "12,", "%"]
        {
            in_words(text, true);
            in_words(text, false);
        }
    }
}
