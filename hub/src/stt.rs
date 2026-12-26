//! Speech to text on this computer, with whisper.cpp (MIT), inside the program.
use crate::lang::{self, Say};
use crate::vad::{RATE, Slower};
use anyhow::{Context, Result};
use std::sync::{Mutex, MutexGuard};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

/// Blocking. The agents' names and the person's own words go along as a hint, so "Iris" is not written as the common
/// word "iris".
pub fn transcribe(sound: &[f32], rate: u32) -> Result<String> {
    let names = crate::agents::load().unwrap_or_default().into_iter().map(|a| a.name);
    run(sound, rate, &hint(crate::settings::load().words, names))
}

/// The model only keeps the end of a long hint, so the names come last.
fn hint(words: Vec<String>, names: impl Iterator<Item = String>) -> String {
    let mut left = 400;
    let fits = |word: &String| {
        left -= word.chars().count() as i32 + 2;
        left > 0
    };
    let words = words.into_iter().take_while(fits).collect::<Vec<_>>();
    let hint = words.into_iter().chain(names).collect::<Vec<_>>().join(", ");
    // A point alone makes it lose the end of a phrase.
    if hint.is_empty() { hint } else { hint + "." }
}

/// Blocking. For the beginning of a phrase that may be calling someone. Told to expect a call, the model hears one
/// even in noise, so that reading only counts as a second opinion.
pub fn transcribe_call(sound: &[f32], rate: u32) -> Result<String> {
    let plain = transcribe(sound, rate)?;
    let agents = crate::agents::load().unwrap_or_default();
    if crate::wake::called(&plain, &agents).is_some() || !crate::wake::may_call(&plain) {
        return Ok(plain);
    }
    let calls: Vec<String> = agents.iter().flat_map(|a| std::iter::once(&a.name).chain(&a.calls)).map(|name| format!("Ei, {name}.")).collect();
    let expected = run(sound, rate, &calls.join(" "))?;
    Ok(if crate::wake::agree(&plain, &expected, &agents) { expected } else { plain })
}

fn run(sound: &[f32], rate: u32, hint: &str) -> Result<String> {
    let mut slow = Vec::new();
    Slower::new(rate).push(sound, |sample| slow.push(sample));
    let mut open = model();
    if open.is_none() {
        *open = Some(load()?);
    }
    let state = open.as_mut().expect("just opened");
    let text = write(state, &[&slow], hint)?;
    if !repeats(&text) {
        return Ok(text);
    }
    crate::log::write("speech: the same words over and over. Reading it again in parts.");
    write(state, &pieces(&slow), hint)
}

fn write(state: &mut WhisperState, pieces: &[&[f32]], hint: &str) -> Result<String> {
    let language = lang::code();
    let mut text = String::new();
    for piece in pieces {
        // The model refuses less than a second.
        let mut piece = piece.to_vec();
        piece.resize(piece.len().max(RATE as usize * 11 / 10), 0.0);

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 2 });
        params.set_language(Some(&language));
        params.set_initial_prompt(&hint.replace('\0', ""));
        params.set_no_context(true);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);

        // It always looks at thirty seconds. Told to look only at the phrase, it takes half the time and mishears hours and names.
        state.full(params, &piece).context("transcribing")?;
        let mut bytes = Vec::new();
        for part in state.as_iter() {
            bytes.extend_from_slice(part.to_bytes()?);
        }
        text.push(' ');
        text.push_str(&String::from_utf8_lossy(&bytes));
    }
    Ok(text.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The model hears thirty seconds at a time, and goes on from the words it wrote before. That makes it mishear less, but
/// a phrase repeated once may then be repeated to the end, and the rest of a long recording is lost.
fn repeats(text: &str) -> bool {
    let words: Vec<String> = text.split_whitespace().map(|word| word.to_lowercase()).collect();
    (3..=12).any(|size| {
        let mut same = 0;
        (size..words.len()).any(|at| {
            same = if words[at] == words[at - size] { same + 1 } else { 0 };
            same >= size * 3
        })
    })
}

/// Parts that each go alone, cut where the person is most quiet.
fn pieces(mut sound: &[f32]) -> Vec<&[f32]> {
    const SECOND: usize = RATE as usize;
    let mut pieces = Vec::new();
    while sound.len() > 28 * SECOND {
        let loud = |at: &usize| sound[*at..*at + SECOND * 3 / 10].iter().map(|s| s * s).sum::<f32>();
        let quiet = (15 * SECOND..27 * SECOND).step_by(SECOND / 20).min_by(|a, b| loud(a).total_cmp(&loud(b))).expect("there are places to look at");
        let (piece, rest) = sound.split_at(quiet + SECOND * 3 / 20);
        pieces.push(piece);
        sound = rest;
    }
    pieces.push(sound);
    pieces
}

/// The model stays open: opening it again for every phrase takes longer than the phrase.
static MODEL: Mutex<Option<WhisperState>> = Mutex::new(None);

/// One that broke in the middle of a phrase is opened again.
fn model() -> MutexGuard<'static, Option<WhisperState>> {
    MODEL.lock().unwrap_or_else(|broken| {
        MODEL.clear_poison();
        let mut model = broken.into_inner();
        *model = None;
        model
    })
}

fn load() -> Result<WhisperState> {
    // The library writes to the terminal what it finds in this computer.
    if std::env::var_os("CLARIM_TRACE").is_none() {
        whisper_rs::install_logging_hooks();
    }
    let path = crate::models::folder().join(crate::models::SPEECH);
    let mut how = WhisperContextParameters::default();
    how.flash_attn(true);
    // For a computer whose graphics card fails with the model.
    if std::env::var_os("CLARIM_CPU").is_some() {
        how.use_gpu(false);
    }
    let context = WhisperContext::new_with_params(&path, how).map_err(|error| {
        crate::log::write(&format!("speech model {}: {error}", path.display()));
        Say::NoSpeechModel
    })?;
    Ok(context.create_state()?)
}

/// When Clarim quits: the graphics card complains if the model is still there at the end.
pub fn close() {
    *model() = None;
}

/// Opens the model ahead of the first phrase.
pub fn warm() -> Result<()> {
    let mut open = model();
    if open.is_none() {
        *open = Some(load()?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_list_of_words_never_costs_a_name() {
        let names = || ["Odin", "Iris"].into_iter().map(str::to_owned);
        assert_eq!(hint(Vec::new(), names()), "Odin, Iris.");
        assert_eq!(hint(Vec::new(), std::iter::empty()), "");
        assert_eq!(hint(vec!["Tauri".into(), "Postgres".into()], names()), "Tauri, Postgres, Odin, Iris.");
        let long = hint(vec!["palavra".into(); 900], names());
        assert!(long.ends_with(", Odin, Iris.") && long.len() < 420, "{}", long.len());
    }

    #[test]
    fn only_a_loop_is_a_repetition() {
        let phrase = "e eu vou ver isso amanhã, ";
        assert!(repeats(&format!("Primeiro o site. {}", phrase.repeat(6))));
        assert!(repeats(&"obrigado por assistir. ".repeat(5)));
        for fine in ["", "Sim.", "não não não não não, para com isso", &phrase.repeat(2), "um dois três quatro cinco seis sete oito nove dez onze doze treze"]
        {
            assert!(!repeats(fine), "{fine}");
        }
    }

    #[test]
    fn a_long_recording_is_cut_where_it_is_quiet() {
        let second = RATE as usize;
        let mut sound = vec![0.3; 70 * second];
        sound[20 * second..21 * second].fill(0.0);
        sound[40 * second..41 * second].fill(0.01);
        let pieces = pieces(&sound);
        let ends: Vec<f32> = pieces
            .iter()
            .scan(0, |at, piece| {
                *at += piece.len();
                Some(*at as f32 / second as f32)
            })
            .collect();
        assert!(ends.len() == 4 && (20.0..21.0).contains(&ends[0]) && (40.0..41.0).contains(&ends[1]) && ends[3] == 70.0, "{ends:?}");
        assert_eq!(super::pieces(&sound[..second]).len(), 1);
    }

    /// Needs the model and a recording: `CLARIM_WAV=file.wav cargo test --release -p clarim-hub -- --ignored --nocapture phrase`.
    #[test]
    #[ignore]
    fn how_long_a_phrase_takes() {
        let mut reader = hound::WavReader::open(std::env::var("CLARIM_WAV").unwrap()).unwrap();
        let sound: Vec<f32> = reader.samples::<i16>().map(|s| f32::from(s.unwrap()) / 32768.0).collect();
        super::warm().unwrap();
        for _ in 0..5 {
            let start = std::time::Instant::now();
            let text = super::transcribe(&sound, reader.spec().sample_rate).unwrap();
            println!("{:.2?} {text}", start.elapsed());
        }
        super::close();
    }

    /// Needs the model and a list of recordings, one path in each line: `CLARIM_WAVS=list.txt`, as above.
    #[test]
    #[ignore]
    fn what_each_recording_says() {
        let list = std::fs::read_to_string(std::env::var("CLARIM_WAVS").unwrap()).unwrap();
        let start = std::time::Instant::now();
        super::warm().unwrap();
        println!("open {:.2?}", start.elapsed());
        for path in list.lines() {
            let mut reader = hound::WavReader::open(path).unwrap();
            let channels = reader.spec().channels as usize;
            let sound: Vec<f32> = reader.samples::<i16>().step_by(channels).map(|s| f32::from(s.unwrap()) / 32768.0).collect();
            let start = std::time::Instant::now();
            let text = super::transcribe(&sound, reader.spec().sample_rate).unwrap();
            println!("{}\t{}\t{text}", path.rsplit('/').next().unwrap(), start.elapsed().as_millis());
        }
        super::close();
    }

    /// Needs the models. Each line of `CLARIM_LINES=file.txt` is said by the voices of this computer, and heard again.
    #[test]
    #[ignore]
    fn what_is_said_is_heard() {
        let faster = std::env::var("CLARIM_FASTER").map_or(0, |percent| percent.parse().unwrap());
        for (number, line) in std::fs::read_to_string(std::env::var("CLARIM_LINES").unwrap()).unwrap().lines().enumerate() {
            let language = crate::lang::of(line);
            let words = crate::words::in_language(line, &language);
            println!("{line}\n   {words}");
            for voice in std::env::var("CLARIM_VOICES").as_deref().unwrap_or("M5,pm_alex").split(',') {
                let kokoro = voice.contains('_').then(|| (24_000, crate::kokoro::synthesize(&words, &language, voice, faster).unwrap()));
                let (rate, samples) = kokoro.unwrap_or_else(|| crate::local::synthesize(&words, &language, voice, faster).unwrap());
                println!("   {voice} {:.1} s: {}", samples.len() as f32 / rate as f32, transcribe(&samples, rate).unwrap());
                // To hear the same sound again, with other hints.
                if let Some(folder) = std::env::var_os("CLARIM_OUT") {
                    let name = std::path::Path::new(&folder).join(format!("{number:02}-{voice}.wav"));
                    let how = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
                    let mut file = hound::WavWriter::create(name, how).unwrap();
                    samples.iter().for_each(|sample| file.write_sample((sample.clamp(-1.0, 1.0) * 32767.0) as i16).unwrap());
                    file.finalize().unwrap();
                }
            }
        }
        close();
    }

    /// Needs the models and a recording, as above. The same phrase heard and said many times: the memory must stop growing.
    #[test]
    #[ignore]
    fn a_long_day() {
        let mut reader = hound::WavReader::open(std::env::var("CLARIM_WAV").unwrap()).unwrap();
        let sound: Vec<f32> = reader.samples::<i16>().map(|s| f32::from(s.unwrap()) / 32768.0).collect();
        for round in 0..=60 {
            let text = transcribe(&sound, reader.spec().sample_rate).unwrap();
            crate::local::synthesize(&text, "pt", ["M1", "M5", "F4"][round % 3], 0).unwrap();
            if round % 15 == 0 {
                let used = std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().unwrap();
                println!("after {round}: {} MB", String::from_utf8_lossy(&used.stdout).trim().parse::<u64>().unwrap() / 1024);
            }
        }
        close();
    }
}
