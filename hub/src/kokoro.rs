//! Text to speech on this computer: Kokoro (Apache-2.0), 54 voices that can be mixed, three of them Brazilian.
//! Follows the use in https://github.com/thewh1teagle/kokoro-onnx (MIT). The pronunciation comes from the program
//! `espeak-ng` (GPL), run as a program of its own and never linked into this one.
use crate::rpc::{find, quiet};
use anyhow::{Context, Result, ensure};
use ort::session::Session;
use ort::value::Tensor;
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

pub const RATE: u32 = 24_000;
/// The most sounds the model reads at once.
const LONGEST: usize = 500;
/// Numbers of one style. A voice has one style for each length of text.
const STYLE: usize = 256;

struct Engine {
    model: Session,
    sounds: HashMap<char, i64>,
}

static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);

/// One that broke in the middle of a sentence is opened again, or there would be no voice until the next start.
fn engine() -> MutexGuard<'static, Option<Engine>> {
    ENGINE.lock().unwrap_or_else(|broken| {
        ENGINE.clear_poison();
        let mut engine = broken.into_inner();
        *engine = None;
        engine
    })
}

fn folder() -> PathBuf {
    crate::models::folder().join("kokoro")
}

/// Loads the model ahead of the first sentence.
pub fn warm() -> Result<()> {
    let mut engine = engine();
    if engine.is_none() {
        let path = folder().join("kokoro-v1.0.onnx");
        let model = crate::session()?.commit_from_file(&path).with_context(|| format!("opening {}", path.display()))?;
        *engine = Some(Engine { model, sounds: serde_json::from_str(include_str!("kokoro.json"))? });
    }
    Ok(())
}

/// `voice` is one voice, or an even mix of several: `pf_dora+af_heart`. `faster` is in percent. Blocking.
pub fn synthesize(text: &str, language: &str, voice: &str, faster: i32) -> Result<Vec<f32>> {
    let (style, clauses) = (style(voice)?, clauses(text));
    let sounds = clauses.iter().map(|(words, mark)| Ok(format!("{}{mark}", pronounce(words, language)?))).collect::<Result<Vec<_>>>()?;
    warm()?;
    let mut engine = engine();
    let engine = engine.as_mut().context("Kokoro is not loaded")?;

    let mut batches: Vec<Vec<i64>> = vec![Vec::new()];
    for clause in sounds {
        let ids: Vec<i64> = clause.chars().filter_map(|sound| engine.sounds.get(&sound).copied()).collect();
        for ids in ids.chunks(LONGEST) {
            if batches.last().unwrap().len() + ids.len() > LONGEST {
                batches.push(Vec::new());
            }
            batches.last_mut().unwrap().extend(ids);
        }
    }

    let mut samples = Vec::new();
    for ids in batches.into_iter().filter(|ids| !ids.is_empty()) {
        let row = (ids.len().min(style.len() / STYLE) - 1) * STYLE;
        let ids: Vec<i64> = std::iter::once(0).chain(ids).chain([0]).collect();
        let output = engine.model.run(ort::inputs! {
            "tokens" => Tensor::from_array((vec![1, ids.len() as i64], ids))?,
            "style" => Tensor::from_array((vec![1, STYLE as i64], style[row..row + STYLE].to_vec()))?,
            "speed" => Tensor::from_array((vec![1i64], vec![crate::voice::pace(faster)]))?
        })?;
        if !samples.is_empty() {
            samples.resize(samples.len() + RATE as usize / 4, 0.0);
        }
        samples.extend(trim(output["audio"].try_extract_tensor::<f32>()?.1));
    }
    ensure!(!samples.is_empty(), "nothing to say");
    Ok(samples)
}

fn style(voice: &str) -> Result<Vec<f32>> {
    let path = folder().join("voices-v1.0.bin");
    let mut voices = zip::ZipArchive::new(std::fs::File::open(&path).with_context(|| format!("opening {}", path.display()))?)?;
    let names: Vec<&str> = voice.split('+').collect();
    let mut mix = Vec::new();
    for name in &names {
        let mut raw = Vec::new();
        voices.by_name(&format!("{name}.npy")).with_context(|| format!("no voice {name}"))?.read_to_end(&mut raw)?;
        // The .npy format: a magic word, two bytes of version, the length of a text header, the header, the numbers.
        ensure!(raw.starts_with(b"\x93NUMPY\x01"), "{name} is in an unknown format");
        let start = 10 + usize::from(u16::from_le_bytes([raw[8], raw[9]]));
        let numbers = raw[start..].as_chunks().0.iter().map(|bytes| f32::from_le_bytes(*bytes) / names.len() as f32);
        if mix.is_empty() {
            mix = numbers.collect();
        } else {
            mix.iter_mut().zip(numbers).for_each(|(sum, n)| *sum += n);
        }
    }
    ensure!(mix.len() >= STYLE, "{voice} is empty");
    Ok(mix)
}

/// The text cut at its punctuation, with the mark that follows each part. A comma inside a number stays.
fn clauses(text: &str) -> Vec<(String, String)> {
    let letters: Vec<char> = text.chars().collect();
    let (mut parts, mut words) = (Vec::new(), String::new());
    for (i, &c) in letters.iter().enumerate() {
        let ends = letters.get(i + 1).is_none_or(|next| !next.is_alphanumeric());
        if ".,;:!?…".contains(c) && ends {
            let words = std::mem::take(&mut words);
            if words.chars().any(char::is_alphanumeric) {
                parts.push((words.trim().to_owned(), format!("{c} ")));
            }
        } else {
            words.push(if "\"“”()[]*_".contains(c) { ' ' } else { c });
        }
    }
    if words.chars().any(char::is_alphanumeric) {
        parts.push((words.trim().to_owned(), String::new()));
    }
    parts
}

fn pronounce(words: &str, language: &str) -> Result<String> {
    let accent = match language {
        "pt" => "pt-br",
        "en" => "en-us",
        other => other,
    };
    // It would say "i agudo" for the letter alone.
    let words = words
        .split_inclusive([' ', '-', ',', '.'])
        .map(|word| word.strip_prefix('í').filter(|rest| rest.len() < 2).map_or(word.into(), |rest| format!("i{rest}")));
    let spoken = quiet(find("espeak-ng"))
        .args(["-q", "--ipa", "-v", accent, "--", &words.collect::<String>()])
        .output()
        .context("Kokoro needs the program espeak-ng, which is not installed")?;
    ensure!(spoken.status.success(), "espeak-ng: {}", String::from_utf8_lossy(&spoken.stderr).trim());
    Ok(String::from_utf8(spoken.stdout)?.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Without the silence the model leaves around a sentence.
fn trim(samples: &[f32]) -> &[f32] {
    let margin = RATE as usize / 20;
    let loud = |s: &f32| s.abs() > 0.01;
    let start = samples.iter().position(loud).unwrap_or(0).saturating_sub(margin);
    let end = samples.iter().rposition(loud).map_or(samples.len(), |last| (last + margin).min(samples.len()));
    &samples[start..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cut_at_punctuation_but_not_inside_numbers() {
        let parts = clauses("Oi, levou 2,5 segundos. Tudo \"certo\"?");
        let parts: Vec<(&str, &str)> = parts.iter().map(|(words, mark)| (words.as_str(), mark.as_str())).collect();
        assert_eq!(parts, [("Oi", ", "), ("levou 2,5 segundos", ". "), ("Tudo  certo", "? ")]);
    }
}
