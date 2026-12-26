//! Text to speech on this computer, with no internet: Supertonic 3, ten voices (`M1` to `M5`, `F1` to `F5`).
//! Follows `rust/src/helper.rs` of https://github.com/supertone-oss-archive/supertonic (MIT). The model itself is
//! under OpenRAIL-M and is not part of this repository.
use anyhow::{Context, Result};
use ort::session::Session;
use ort::value::Tensor;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use unicode_normalization::UnicodeNormalization;

/// More steps sound better and take longer.
const STEPS: usize = 8;
const SPEED: f32 = 1.05;
/// Pieces longer than this are read worse, so the text is cut between sentences.
const LONGEST: usize = 280;

struct Engine {
    duration: Session,
    encoder: Session,
    estimator: Session,
    vocoder: Session,
    letters: Vec<i64>,
    rate: u32,
    chunk: usize,
    depth: usize,
}

/// The languages the model knows. The others are read without saying which.
const LANGUAGES: [&str; 31] = [
    "en", "ko", "ja", "ar", "bg", "cs", "da", "de", "el", "es", "et", "fi", "fr", "hi", "hr", "hu", "id", "it", "lt", "lv", "nl", "pl", "pt", "ro", "ru", "sk",
    "sl", "sv", "tr", "uk", "vi",
];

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

type Numbers = (Vec<i64>, Vec<f32>);

fn folder() -> PathBuf {
    crate::models::folder().join("supertonic-3")
}

/// Loads the model ahead of the first sentence.
pub fn warm() -> Result<()> {
    let mut engine = engine();
    if engine.is_none() {
        *engine = Some(Engine::load(&folder().join("onnx"))?);
    }
    Ok(())
}

/// The sample rate and the samples. `faster` is in percent. Blocking.
pub fn synthesize(text: &str, language: &str, voice: &str, faster: i32) -> Result<(u32, Vec<f32>)> {
    warm()?;
    let style = json(&folder().join("voice_styles").join(format!("{voice}.json")))?;
    let (tone, pace) = (numbers(&style["style_ttl"])?, numbers(&style["style_dp"])?);
    let mut engine = engine();
    let engine = engine.as_mut().context("the local voice is not loaded")?;
    let mut samples = Vec::new();
    for piece in pieces(text) {
        if !samples.is_empty() {
            samples.resize(samples.len() + engine.rate as usize / 4, 0.0);
        }
        samples.extend(engine.speak(&piece, language, &tone, &pace, SPEED * crate::voice::pace(faster))?);
    }
    Ok((engine.rate, samples))
}

impl Engine {
    fn load(folder: &Path) -> Result<Self> {
        let open = |name: &str| -> Result<Session> {
            let path = folder.join(name);
            crate::session()?.commit_from_file(&path).with_context(|| format!("opening {}", path.display()))
        };
        let config = json(&folder.join("tts.json"))?;
        let number = |a: &str, b: &str| config[a][b].as_u64().with_context(|| format!("no {a}.{b}")).map(|n| n as usize);
        let compress = number("ttl", "chunk_compress_factor")?;
        Ok(Self {
            duration: open("duration_predictor.onnx")?,
            encoder: open("text_encoder.onnx")?,
            estimator: open("vector_estimator.onnx")?,
            vocoder: open("vocoder.onnx")?,
            letters: serde_json::from_value(json(&folder.join("unicode_indexer.json"))?)?,
            rate: number("ae", "sample_rate")? as u32,
            chunk: number("ae", "base_chunk_size")? * compress,
            depth: number("ttl", "latent_dim")? * compress,
        })
    }

    fn speak(&mut self, text: &str, language: &str, tone: &Numbers, pace: &Numbers, speed: f32) -> Result<Vec<f32>> {
        let language = if LANGUAGES.contains(&language) { language } else { "na" };
        let text: String = format!("<{language}>{}</{language}>", clean(text));
        let ids: Vec<i64> = text.chars().map(|c| self.letters.get(c as usize).copied().unwrap_or(-1)).collect();
        let long = ids.len() as i64;
        let ids = Tensor::from_array((vec![1, long], ids))?;
        let text_mask = Tensor::from_array((vec![1, 1, long], vec![1f32; long as usize]))?;
        let tone = Tensor::from_array(tone.clone())?;
        let pace = Tensor::from_array(pace.clone())?;

        let output = self.duration.run(ort::inputs! {"text_ids" => &ids, "style_dp" => &pace, "text_mask" => &text_mask})?;
        let seconds = output["duration"].try_extract_tensor::<f32>()?.1[0] / speed;
        let output = self.encoder.run(ort::inputs! {"text_ids" => &ids, "style_ttl" => &tone, "text_mask" => &text_mask})?;
        let (shape, data) = output["text_emb"].try_extract_tensor::<f32>()?;
        let meaning = Tensor::from_array((shape.to_vec(), data.to_vec()))?;

        let length = (seconds * self.rate as f32) as usize;
        let frames = length.div_ceil(self.chunk);
        let shape = vec![1, self.depth as i64, frames as i64];
        let mask = Tensor::from_array((vec![1, 1, frames as i64], vec![1f32; frames]))?;
        let steps = Tensor::from_array((vec![1i64], vec![STEPS as f32]))?;
        let mut sound = noise(self.depth * frames);
        for step in 0..STEPS {
            let noisy = Tensor::from_array((shape.clone(), sound))?;
            let step = Tensor::from_array((vec![1i64], vec![step as f32]))?;
            let output = self.estimator.run(ort::inputs! {
                "noisy_latent" => &noisy, "text_emb" => &meaning, "style_ttl" => &tone, "latent_mask" => &mask,
                "text_mask" => &text_mask, "current_step" => &step, "total_step" => &steps
            })?;
            sound = output["denoised_latent"].try_extract_tensor::<f32>()?.1.to_vec();
        }
        let sound = Tensor::from_array((shape, sound))?;
        let output = self.vocoder.run(ort::inputs! {"latent" => &sound})?;
        let samples = output["wav_tts"].try_extract_tensor::<f32>()?.1;
        Ok(samples[..length.min(samples.len())].to_vec())
    }
}

fn json(path: &Path) -> Result<Value> {
    let raw = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(serde_json::from_slice(&raw)?)
}

fn numbers(style: &Value) -> Result<Numbers> {
    let data: Vec<Vec<Vec<f32>>> = serde_json::from_value(style["data"].clone())?;
    Ok((serde_json::from_value(style["dims"].clone())?, data.into_iter().flatten().flatten().collect()))
}

/// Normally distributed, and the same every time: a sentence always comes out in the same way.
fn noise(count: usize) -> Vec<f32> {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        ((seed >> 11) as f64 + 1.0) / ((1u64 << 53) as f64 + 1.0)
    };
    (0..count).map(|_| ((-2.0 * next().ln()).sqrt() * (std::f64::consts::TAU * next()).cos()) as f32).collect()
}

fn clean(text: &str) -> String {
    let text = text.replace('@', " arroba ").replace(['—', '–', '‑'], "-").replace(['“', '”'], "\"").replace(['‘', '’', '´'], "'");
    let known = |c: &char| !matches!(*c as u32, 0x2190..=0x21FF | 0x2600..=0x27BF | 0x1F000..=0x1FAFF | 0xFE0F);
    let text: String = text.chars().filter(known).map(|c| if "_[]|/#\\".contains(c) { ' ' } else { c }).collect();
    let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !text.ends_with(['.', '!', '?', ';', ':', ',', '"', '\'', ')', '…']) {
        text.push('.');
    }
    text.nfkd().collect()
}

/// The pieces that go to the engine, one at a time.
pub fn pieces(text: &str) -> Vec<String> {
    let mut pieces = vec![String::new()];
    let mut add = |part: &str| {
        let last = pieces.last_mut().unwrap();
        if !last.is_empty() && last.chars().count() + part.chars().count() > LONGEST {
            pieces.push(part.to_owned());
        } else {
            last.push_str(part);
        }
    };
    for sentence in text.split_inclusive(['.', '!', '?', ';', ':']) {
        if sentence.chars().count() <= LONGEST {
            add(sentence);
        } else {
            sentence.split_inclusive(' ').for_each(&mut add);
        }
    }
    pieces.retain(|piece| piece.chars().any(char::is_alphanumeric));
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs the model on this computer: `cargo test --release -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn speed() {
        let start = std::time::Instant::now();
        warm().unwrap();
        println!("loaded in {:.1?}", start.elapsed());
        for _ in 0..3 {
            let start = std::time::Instant::now();
            let (rate, samples) = synthesize("Oi, separei o que está pendente no Pessoal. Quer ouvir agora?", "pt", "F1", 0).unwrap();
            println!("{:.1} s of speech in {:.2?}", samples.len() as f32 / rate as f32, start.elapsed());
        }
    }

    #[test]
    fn long_text_is_cut_without_losing_words() {
        let text = format!("{} Fim. {}", "uma frase curta. ".repeat(30), "palavra ".repeat(80));
        let cut = pieces(&text);
        assert!(cut.len() > 3 && cut.iter().all(|piece| piece.chars().count() <= LONGEST));
        assert_eq!(cut.concat().split_whitespace().collect::<Vec<_>>(), text.split_whitespace().collect::<Vec<_>>());
    }

    /// Needs the local voices: `cargo test --release takes -- --ignored --nocapture`. Without sound.
    #[test]
    #[ignore]
    fn how_long_a_sentence_takes() {
        warm().unwrap();
        for words in [
            "Oi.",
            "Vou olhar isso agora.",
            "Terminei: está tudo certo com o projeto.",
            "O estudo ficou pronto e mostrou três caminhos, cada um com uma vantagem clara. Eu começaria pelo primeiro, porque ele já funciona hoje.",
        ] {
            let start = std::time::Instant::now();
            let (rate, sound) = synthesize(words, "pt", "M5", 0).unwrap();
            println!("{:?} for {:.1} s of voice: {words}", start.elapsed(), sound.len() as f32 / rate as f32);
        }
    }

    /// Six agents that answer at once: how long until each voice is made. Without sound.
    #[test]
    #[ignore]
    fn how_long_six_voices_take() {
        let start = std::time::Instant::now();
        warm().unwrap();
        println!("open in {:.1?}", start.elapsed());
        for _ in 0..3 {
            let start = std::time::Instant::now();
            std::thread::scope(|all| {
                for name in ["M1", "F1", "M2", "F2", "M3", "F3"] {
                    all.spawn(move || {
                        synthesize("Entendido, está tudo certo por aqui.", "pt", name, 0).unwrap();
                        println!("{name} after {:.2?}", start.elapsed());
                    });
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            });
        }
    }
}
