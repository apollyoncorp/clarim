//! Text to speech: the voices of this computer, Microsoft's for who chooses one, and the metallic effect.
use crate::agents::Voice;
use crate::engine::{self, Voices};
use crate::lang::{self, Say};
use crate::words::in_language;
use anyhow::{Context, Result, ensure};
use cpal::traits::HostTrait;
use msedge_tts::tts::SpeechConfig;
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source, buffer::SamplesBuffer};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Audio {
    pub rate: u32,
    pub samples: Vec<f32>,
}

/// How loud a voice is, from 0 to 1.
const LOUD: f32 = 0.2;
/// The service usually answers in a second or two, and now and then hangs or refuses. After this long, the voice
/// kept on this computer speaks instead.
const SLOW: Duration = Duration::from_secs(2);
/// When the service last failed. For a minute after it, nobody waits for it.
static FAILED: Mutex<Option<Instant>> = Mutex::new(None);

/// Blocking: call it from `spawn_blocking`.
pub fn synthesize(text: &str, voice: &Voice) -> Result<Audio> {
    say(text, &lang::of(text), voice)
}

fn say(text: &str, language: &str, voice: &Voice) -> Result<Audio> {
    if let Some(name) = voice.name.strip_prefix("local-") {
        return local(text, language, name, voice);
    }
    if let Some(name) = voice.name.strip_prefix("kokoro-") {
        let (rate, samples) = engine::speak(&in_language(text, language), language, name, voice.rate, Voices::Kokoro)?;
        return Ok(finish(rate, samples, voice.metal));
    }
    let (done, audio) = mpsc::channel();
    let failing = FAILED.lock().unwrap().is_some_and(|when| when.elapsed() < Duration::from_secs(60));
    {
        let (text, voice) = (text.to_owned(), voice.clone());
        std::thread::spawn(move || done.send(request(&text, &voice)));
    }
    if !failing && let Ok(Ok(audio)) = audio.recv_timeout(SLOW) {
        return Ok(audio);
    }
    let woman = ["Francisca", "Thalita", "Ava", "Emma"].iter().any(|name| voice.name.contains(name));
    let spare = voice.spare.as_deref().unwrap_or(if woman { "F1" } else { "M2" });
    match local(text, language, spare, voice) {
        Ok(audio) => {
            if !failing {
                *FAILED.lock().unwrap() = Some(Instant::now());
            }
            Ok(audio)
        }
        Err(error) => {
            crate::log::write(&format!("local voice: {error:#}"));
            audio.recv_timeout(Duration::from_secs(20)).context("the voice service did not answer")?
        }
    }
}

fn local(text: &str, language: &str, name: &str, voice: &Voice) -> Result<Audio> {
    let (rate, samples) = engine::speak(&in_language(text, language), language, name, voice.rate, Voices::Supertonic)?;
    Ok(finish(rate, samples, voice.metal))
}

/// Whether a voice can have this name. The others are only checked by how their names are written, because the list of
/// Microsoft's is not here.
pub fn exists(name: &str) -> bool {
    if let Some(name) = name.strip_prefix("local-") {
        return matches!(name.as_bytes(), [b'M' | b'F', b'1'..=b'5']);
    }
    match name.strip_prefix("kokoro-") {
        Some(mix) => mix.split('+').all(|name| name.as_bytes().get(2) == Some(&b'_') && name.len() > 3),
        None => name.ends_with("Neural"),
    }
}

/// How many times as fast, from what is written in percent. Beyond this, words are lost.
pub fn pace(faster: i32) -> f32 {
    1.0 + faster.clamp(-30, 40) as f32 / 100.0
}

fn finish(rate: u32, samples: Vec<f32>, amount: f32) -> Audio {
    let samples = trim(&samples, rate);
    let samples = if amount > 0.0 { metal(samples, rate, amount) } else { samples.to_vec() };
    Audio { rate, samples: level(samples, rate) }
}

/// Every agent and every sentence as loud as the others: engines and voices are up to four times apart.
fn level(mut samples: Vec<f32>, rate: u32) -> Vec<f32> {
    let power: Vec<f32> = samples.chunks((rate / 20).max(1) as usize).map(|c| c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).collect();
    // Pauses do not count.
    let speech = power.iter().copied().fold(0.0, f32::max) * 0.02;
    let voiced: Vec<f32> = power.into_iter().filter(|p| *p > speech).collect();
    let loud = (voiced.iter().sum::<f32>() / voiced.len().max(1) as f32).sqrt();
    if loud > 1e-4 {
        let gain = LOUD / loud;
        // The highest peaks are rounded instead of cut.
        let soft = |s: f32| if s.abs() <= 0.7 { s } else { s.signum() * (0.7 + 0.29 * ((s.abs() - 0.7) / 0.29).tanh()) };
        samples.iter_mut().for_each(|s| *s = soft(*s * gain));
    }
    samples
}

/// Engines leave about a third of a second of silence at each end. A little of it stays, for the first and last sounds.
fn trim(samples: &[f32], rate: u32) -> &[f32] {
    let step = rate as usize / 100;
    let loud = |part: &[f32]| (part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32).sqrt() > 0.004;
    let Some(first) = samples.chunks(step).position(loud) else { return samples };
    let last = samples.chunks(step).rposition(loud).unwrap_or(first);
    &samples[first.saturating_sub(5) * step..((last + 15) * step).min(samples.len())]
}

fn request(text: &str, voice: &Voice) -> Result<Audio> {
    anyhow::ensure!(std::env::var_os("CLARIM_OFFLINE").is_none(), "offline");
    let config = SpeechConfig {
        voice_name: voice.name.clone(),
        audio_format: "audio-24khz-48kbitrate-mono-mp3".into(),
        pitch: voice.pitch,
        rate: voice.rate,
        volume: 0,
    };
    let answer = msedge_tts::tts::client::connect()?.synthesize(text, &config)?;
    decode(answer.audio_bytes, voice)
}

fn decode(bytes: Vec<u8>, voice: &Voice) -> Result<Audio> {
    let decoder = Decoder::new(Cursor::new(bytes)).context("decoding the voice")?;
    let rate = decoder.sample_rate().get();
    Ok(finish(rate, decoder.collect(), voice.metal))
}

/// Opens the engines of this computer that the agents use, which takes seconds. Speaking then takes less than one.
pub fn warm() {
    let voices: Vec<Voice> = crate::agents::load().unwrap_or_default().into_iter().map(|agent| agent.voice).collect();
    if voices.iter().any(|voice| voice.name.starts_with("kokoro-")) {
        let _ = engine::open_mouth(Voices::Kokoro).inspect_err(|error| crate::log::write(&format!("Kokoro: {error:#}")));
    }
    // Also the spare of every voice from the internet.
    if voices.iter().any(|voice| !voice.name.starts_with("kokoro-")) {
        let _ = engine::open_mouth(Voices::Supertonic).inspect_err(|error| crate::log::write(&format!("local voice: {error:#}")));
    }
}

/// A text on its way to be heard. The first part is made at once, and the others while it is read, so that a long answer
/// begins as soon as a short one.
pub struct Speech {
    pub parts: Vec<String>,
    /// And whether no more will come.
    made: Mutex<(Vec<Arc<Audio>>, bool)>,
    more: Condvar,
}

impl Speech {
    /// Blocking, until the first part is made.
    pub fn begin(words: &str, voice: &Voice, stop: &Arc<AtomicBool>) -> Result<Arc<Self>> {
        // A service on the internet may fail in the middle, and the rest would be in another voice.
        let here = voice.name.starts_with("local-") || voice.name.starts_with("kokoro-");
        let parts = if here { parts(words) } else { vec![words.to_owned()] };
        // Of the whole answer: a short beginning can be in any language.
        let language = lang::of(words);
        let first = Arc::new(say(&parts[0], &language, voice)?);
        let speech = Arc::new(Self { made: Mutex::new((vec![first], parts.len() == 1)), parts, more: Condvar::new() });
        if speech.parts.len() > 1 {
            let (speech, voice, stop) = (speech.clone(), voice.clone(), stop.clone());
            std::thread::spawn(move || {
                let rest = || {
                    for part in &speech.parts[1..] {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        match say(part, &language, &voice) {
                            Ok(audio) => speech.made().0.push(Arc::new(audio)),
                            Err(error) => {
                                crate::log::write(&format!("voice: {error:#}"));
                                break;
                            }
                        }
                        speech.more.notify_all();
                    }
                };
                // Should it break, whoever waits for the next part does not wait for ever.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(rest));
                speech.made().1 = true;
                speech.more.notify_all();
            });
        }
        Ok(speech)
    }

    fn made(&self) -> MutexGuard<'_, (Vec<Arc<Audio>>, bool)> {
        self.made.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    /// Blocking, until this part is made. `None` when it will not be.
    pub fn part(&self, index: usize, stop: &AtomicBool) -> Option<Arc<Audio>> {
        let mut made = self.made();
        loop {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            if let Some(audio) = made.0.get(index) {
                return Some(audio.clone());
            }
            if made.1 {
                return None;
            }
            made = self.more.wait_timeout(made, Duration::from_millis(50)).unwrap_or_else(|broken| broken.into_inner()).0;
        }
    }

    pub fn whole(&self) -> bool {
        self.made().0.len() == self.parts.len()
    }

    /// The words of the text, by the spaces between them, that were read before this part and with it.
    pub fn words(&self, index: usize) -> (usize, usize) {
        let spaces = |parts: &[String]| parts.iter().map(|part| part.matches(' ').count()).sum::<usize>();
        let last = usize::from(index + 1 == self.parts.len());
        (spaces(&self.parts[..index]), spaces(&self.parts[..=index]) + last)
    }
}

/// Cut where a sentence ends: a short beginning, and then longer and longer parts, each made while the one before is read.
fn parts(words: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut before = "";
    for word in words.split_inclusive(' ') {
        let least = [25, 80, 200][parts.len().min(3) - 1];
        let part = parts.last_mut().unwrap();
        // `Dr.` and `2.` end no sentence.
        let ended = before.ends_with(['!', '?', '…']) || before.ends_with(['.', ':', ';']) && before.chars().filter(|c| c.is_alphabetic()).count() > 3;
        if ended && part.chars().count() >= least {
            parts.push(word.to_owned());
        } else {
            part.push_str(word);
        }
        before = word.trim_end();
    }
    // A few words alone at the end are read together with what comes before.
    if parts.len() > 2 && parts.last().is_some_and(|last| last.chars().count() < 40) {
        let last = parts.pop().unwrap();
        parts.last_mut().unwrap().push_str(&last);
    }
    parts
}

impl Audio {
    pub fn seconds(&self) -> f32 {
        self.samples.len() as f32 / self.rate as f32
    }

    /// Loudness from 0 to 1, twenty values per second: what moves the ring while the agent speaks.
    pub fn levels(&self) -> Vec<f32> {
        let loud: Vec<f32> = self.samples.chunks((self.rate / 20) as usize).map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt()).collect();
        let peak = loud.iter().copied().fold(1e-6, f32::max);
        loud.into_iter().map(|v| (v / peak * 100.0).round() / 100.0).collect()
    }
}

pub fn play(audio: &Audio, volume: f32, stop: &AtomicBool) -> Result<()> {
    Speaker::default().play(audio, true, volume, stop)
}

/// It stays open between the parts of a speech.
#[derive(Default)]
pub struct Speaker(Option<Open>);

struct Open {
    sink: MixerDeviceSink,
    wireless: bool,
    /// Nothing was played in it yet.
    fresh: bool,
    failed: Arc<AtomicBool>,
}

impl Speaker {
    /// Blocking: returns when the audio ends, or as soon as `stop` turns true. A speaker can refuse to open or fall
    /// silent for a while, as a Bluetooth headset does right after its microphone was in use: then it is opened again
    /// and the speech goes on from where it was.
    pub fn play(&mut self, audio: &Audio, last: bool, volume: f32, stop: &AtomicBool) -> Result<()> {
        let mut heard = Duration::ZERO;
        let mut failure = None;
        for _ in 0..20 {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let open = match self.0.take() {
                Some(open) => Ok(open),
                None => open(),
            };
            match open.and_then(|mut open| play_from(&mut open, audio, last, &mut heard, volume, stop).map(|()| open)) {
                Ok(open) => {
                    self.0 = Some(open);
                    return Ok(());
                }
                Err(error) => {
                    crate::log::write(&format!("speaker: {error:#}. Opening it again."));
                    failure = Some(error);
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err(failure.unwrap().context(Say::NoSpeaker))
    }
}

fn open() -> Result<Open> {
    let device = cpal::default_host().default_output_device().context("no speaker")?;
    let wireless = wireless(&device);
    let failed = Arc::<AtomicBool>::default();
    let report = failed.clone();
    let mut sink = DeviceSinkBuilder::from_device(device)?
        .with_buffer_size(cpal::BufferSize::Default)
        .with_error_callback(move |error: cpal::Error| {
            crate::log::write(&format!("speaker: {error}"));
            report.store(true, Ordering::Relaxed);
        })
        .open_stream()?;
    sink.log_on_drop(false);
    Ok(Open { sink, wireless, fresh: true, failed })
}

fn play_from(open: &mut Open, audio: &Audio, last: bool, heard: &mut Duration, volume: f32, stop: &AtomicBool) -> Result<()> {
    // A wireless headset takes a moment to wake up, and would eat the first word.
    let lead = if open.wireless && open.fresh { Duration::from_millis(250) } else { Duration::ZERO };
    open.fresh = false;
    let player = Player::connect_new(open.sink.mixer());
    player.set_volume(volume);
    let start = (heard.as_secs_f32() * audio.rate as f32) as usize;
    let quiet = (lead.as_secs_f32() * audio.rate as f32) as usize;
    // The speaker closes when the last sample leaves the program, before it is heard: much before, in a wireless headset.
    let tail = match (last, open.wireless) {
        (false, _) => 0.0,
        (true, false) => 0.06,
        (true, true) => 0.3,
    };
    let samples = std::iter::repeat_n(0.0, quiet)
        .chain(audio.samples.iter().skip(start).copied())
        .chain(std::iter::repeat_n(0.0, (tail * audio.rate as f32) as usize))
        .collect::<Vec<_>>();
    player.append(crate::room::Tap::new(SamplesBuffer::new(1u16.try_into()?, audio.rate.try_into()?, samples)));

    let before = *heard;
    let (mut last, mut moved) = (Duration::ZERO, Instant::now());
    while !player.empty() && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(15));
        let now = player.get_pos();
        if now != last {
            (last, moved) = (now, Instant::now());
            *heard = before + now.saturating_sub(lead);
        }
        ensure!(!open.failed.load(Ordering::Relaxed), "the sound was interrupted");
        ensure!(moved.elapsed() < Duration::from_millis(1500), "the sound stopped moving");
    }
    Ok(())
}

/// macOS names a Bluetooth device after its address: `15-21-FD-DE-0C-FE:output`.
pub fn wireless(device: &cpal::Device) -> bool {
    use cpal::traits::DeviceTrait;
    device.id().is_ok_and(|id| {
        let id = id.to_string();
        (id.ends_with(":input") || id.ends_with(":output")) && id.matches('-').count() >= 5
    })
}

pub fn save(audio: &Audio, path: &std::path::Path) -> Result<()> {
    let spec = hound::WavSpec { channels: 1, sample_rate: audio.rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for sample in &audio.samples {
        writer.write_sample((sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16)?;
    }
    Ok(writer.finalize()?)
}

/// Metallic resonance, a second slightly late voice and a faint buzz. Adapted from OpenUltron,
/// `src/ultron/ultron_voice.py` (Apache-2.0, https://github.com/codeWithNitish01/OpenUltron).
fn metal(x: &[f32], rate: u32, amount: f32) -> Vec<f32> {
    let sr = rate as f32;
    let (comb_delay, late_delay) = ((sr * 0.0085) as usize, (sr * 0.021) as usize);
    // Second-order Butterworth low-pass at 260 Hz.
    let w = 2.0 * std::f32::consts::PI * 260.0 / sr;
    let alpha = w.sin() / std::f32::consts::SQRT_2;
    let a0 = 1.0 + alpha;
    let (b0, b1) = ((1.0 - w.cos()) / 2.0 / a0, (1.0 - w.cos()) / a0);
    let (a1, a2) = (-2.0 * w.cos() / a0, (1.0 - alpha) / a0);
    let (mut z1, mut z2) = (0.0, 0.0);
    let mut comb = vec![0.0f32; x.len()];
    let mut out = Vec::with_capacity(x.len());
    for (i, &s) in x.iter().enumerate() {
        comb[i] = s + if i >= comb_delay { 0.5 * comb[i - comb_delay] } else { 0.0 };
        let late = if i >= late_delay { x[i - late_delay] } else { 0.0 };
        let low = b0 * s + z1;
        z1 = b1 * s - a1 * low + z2;
        z2 = b0 * s - a2 * low;
        let ring = s * (2.0 * std::f32::consts::PI * 46.0 * i as f32 / sr).sin();
        out.push(s + amount * (0.32 * comb[i] + 0.28 * late + 0.55 * low + 0.12 * ring));
    }
    out
}

/// More than this is over half a minute of voice, and takes many seconds to be made.
const MOST_READ: usize = 400;

/// What is read aloud: the first paragraph, without code or markdown marks. The headings before it come along.
/// An agent can write anything, and a mistake here costs one reading, not the conversation with all of them.
pub fn speakable(answer: &str) -> String {
    std::panic::catch_unwind(|| first_words(answer)).unwrap_or_else(|_| Say::RestInChat.text().into())
}

fn first_words(answer: &str) -> String {
    let mut code = false;
    let mut only_headings = true;
    let mut words = String::new();
    for line in answer.lines() {
        let line = line.trim();
        if line.starts_with("```") {
            code = !code;
            continue;
        }
        if code || line.starts_with('|') {
            continue;
        }
        if line.is_empty() {
            if only_headings { continue } else { break }
        }
        let heading = line.starts_with('#');
        only_headings &= heading;
        let item = heading || line.starts_with(['-', '*', '•']) && line.chars().nth(1) == Some(' ') || numbered(line);
        let mut line = line.trim_start_matches(['#', '>', '*', '•', ' ']);
        // `-5 °C` is below zero.
        while let Some(rest) = line.strip_prefix('-').filter(|rest| !rest.starts_with(|c: char| c.is_ascii_digit() || matches!(c, 'R' | 'U' | '$' | '€'))) {
            line = rest.trim_start_matches(['#', '>', '*', '•', ' ']);
        }
        if !words.is_empty() {
            words.push(' ');
        }
        // `[text](address)` is read as `text`.
        let mut rest = line;
        while let Some(open) = rest.find("](") {
            let Some(close) = rest[open..].find(')') else { break };
            words.push_str(&rest[..open]);
            rest = &rest[open + close + 1..];
        }
        words.push_str(rest);
        // Each one ends in a pause, or they are read as one long sentence.
        if item && !rest.trim_end_matches(['*', '`']).ends_with(['.', '!', '?', ':', ';', ',', '…']) {
            words.push('.');
        }
    }
    words.retain(|c| !matches!(c, '*' | '`' | '['));
    // An address read letter by letter says nothing.
    let words: Vec<&str> = words.split(' ').map(|word| if word.contains("://") { "link" } else { word }).collect();
    short(words.join(" "))
}

/// `1. ` or `2) `.
fn numbered(line: &str) -> bool {
    let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.len() < line.len() && (rest.starts_with(". ") || rest.starts_with(") "))
}

/// Only the first sentences of a long text, and where the rest is.
fn short(words: String) -> String {
    if words.chars().count() <= MOST_READ {
        return words;
    }
    let (mut end, mut space, mut before) = (0, 0, ' ');
    for (at, c) in words.char_indices().take(MOST_READ) {
        if c == ' ' {
            space = at;
            if matches!(before, '.' | '!' | '?' | ':' | ';') {
                end = at;
            }
        }
        before = c;
    }
    let cut = [end, space].into_iter().find(|at| *at > 0).unwrap_or_else(|| words.char_indices().nth(MOST_READ).map_or(words.len(), |(at, _)| at));
    let stop = if end > 0 { "" } else { "." };
    format!("{}{stop} {}", &words[..cut], Say::RestInChat.text())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_around_the_voice_is_cut() {
        let mut samples = vec![0.0; 24000];
        samples[8000..16000].fill(0.2);
        let cut = trim(&samples, 24000);
        assert!((8000 + 1000..8000 + 5500).contains(&cut.len()), "{}", cut.len());
        assert_eq!(cut.iter().filter(|s| **s > 0.0).count(), 8000);
        assert_eq!(trim(&[0.0; 500], 24000).len(), 500);
    }

    #[test]
    fn reads_only_the_first_paragraph_without_marks() {
        let answer = "```sh\nls\n```\n\n**Pronto.** Veja o [plano](https://example.com/x) em `docs`.\nFalta um item.\n\nDetalhes longos.";
        assert_eq!(speakable(answer), "Pronto. Veja o plano em docs. Falta um item.");
        assert_eq!(speakable("Está em https://example.com/a?b=1 desde ontem."), "Está em link desde ontem.");
    }

    #[test]
    fn headings_and_lists_have_pauses() {
        assert_eq!(speakable("## Resultado\n\nEstá pronto. Faltam:\n- o site\n2. o e-mail,\n\nMais."), "Resultado. Está pronto. Faltam: o site. 2. o e-mail,");
    }

    #[test]
    fn every_kind_of_bullet_is_a_pause() {
        assert_eq!(speakable("• um\n• dois\n- três\n* quatro"), "um. dois. três. quatro.");
        assert_eq!(speakable("•"), "");
        assert_eq!(speakable("-5°C em Curitiba.\n- -12% no mês\n-R$ 50\n-solto"), "-5°C em Curitiba. -12% no mês. -R$ 50 solto");
        assert_eq!(speakable("•sem espaço"), "sem espaço");
    }

    #[test]
    fn a_long_answer_is_read_only_at_the_beginning() {
        let read = speakable(&"O valor é 3.500 e foi conferido por todos hoje. ".repeat(60));
        assert!(read.chars().count() < MOST_READ + 30 && read.contains("hoje. ") && !read.contains("3. "), "{read}");
        for odd in ["á".repeat(3000), "palavra ".repeat(300), format!("{}. fim", "ç".repeat(399))] {
            assert!(speakable(&odd).chars().count() < MOST_READ + 30);
        }
    }

    /// Whatever an agent writes, the voice gets words it can read, and soon.
    #[test]
    fn nothing_an_agent_writes_breaks_the_reading() {
        let parts = [
            "R$",
            "US$ ",
            "1",
            "0",
            "99999999999999999999999",
            ".",
            ",",
            "/",
            ":",
            "h",
            "%",
            "~",
            "º",
            "`",
            "```",
            "\n",
            "\n\n",
            "[",
            "](",
            ")",
            "|",
            "#",
            "- ",
            "* ",
            "• ",
            "•",
            " ",
            "á",
            "ção",
            "🎉",
            "👨‍👩‍👧",
            "\u{301}",
            "\u{202e}",
            "\0",
            "@",
            "http://",
            "x",
            "GB",
            "mil",
            "12:60",
            "31/02",
            "2026-13-40",
            "v1.2.3",
            "→",
            "<",
            "=",
            "日本",
            "ﷺ",
        ];
        let mut dice = 7u32;
        for _ in 0..20_000 {
            let mut text = String::new();
            for _ in 0..1 + dice % 24 {
                dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                text.push_str(parts[(dice >> 8) as usize % parts.len()]);
            }
            let words = first_words(&text);
            for language in ["pt", "en"] {
                crate::local::pieces(&crate::words::in_language(&words, language));
            }
        }
    }

    #[test]
    fn every_voice_is_as_loud_as_the_others() {
        let x: Vec<f32> = (0..24_000).map(|i| (i as f32 * 0.05).sin() * 0.4).collect();
        let quiet = x.iter().map(|s| s * 0.1).chain(vec![0.0; 24_000]).collect::<Vec<_>>();
        for sound in [level(x.clone(), 24_000), level(metal(&x, 24_000, 1.0), 24_000), level(quiet, 24_000)] {
            let loud = (sound[..24_000].iter().map(|s| s * s).sum::<f32>() / 24_000.0).sqrt();
            assert!((loud - LOUD).abs() < 0.01, "{loud}");
        }
        let burst: Vec<f32> = (0..24_000).map(|i| if i % 4000 == 0 { 1.0 } else { (i as f32 * 0.05).sin() * 0.01 }).collect();
        assert!(level(burst, 24_000).iter().all(|s| s.abs() <= 1.0));
        assert_eq!(level(vec![0.0; 100], 24_000), [0.0; 100]);
    }

    #[test]
    fn a_long_answer_begins_with_a_short_part() {
        let text = "Está pronto. O Dr. Silva conferiu 2. depois, e os três testes passaram hoje cedo. Falta trocar a versão, o que faço quando \
                    você disser que pode. Também achei um defeito novo no volume da voz, que já está corrigido e entra na mesma troca. Quer que eu faça agora?";
        let cut = parts(text);
        assert_eq!(cut.concat(), text);
        assert_eq!(cut[0], "Está pronto. O Dr. Silva conferiu 2. depois, e os três testes passaram hoje cedo. ");
        assert_eq!(cut.len(), 2, "{cut:?}");
        assert_eq!(parts("Oi."), ["Oi."]);
        assert_eq!(parts(""), [""]);
        let speech = Speech { parts: cut, made: Mutex::default(), more: Condvar::new() };
        let all = text.split(' ').count();
        assert_eq!((speech.words(0), speech.words(1)), ((0, 15), (15, all)));
    }
}
