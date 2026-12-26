//! Takes the agents' own voices out of the microphone, so that a person without a headset can call one while another
//! speaks. What goes to the speaker is known, and `sonora` (BSD-3, the way WebRTC does it) finds it in what comes back.
use crate::vad::{RATE, Slower};
use anyhow::{Result, anyhow};
use parking_lot::Mutex;
use rodio::Source;
use sonora::config::EchoCanceller;
use sonora::{AudioProcessing, Config, StreamConfig};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 10 ms, which is how `sonora` works.
const FRAME: usize = RATE as usize / 100;
/// The microphone waits this long, because the speaker and the microphone each give their sound in pieces: what was
/// played always has to be here before its echo.
const WAIT: usize = 6 * FRAME;

/// What went to the speaker and was not compared yet. `None` while nobody listens.
static PLAYED: Mutex<Option<VecDeque<f32>>> = Mutex::new(None);

/// The agents speak softer, because a person may be speaking too.
static SOFTER: AtomicBool = AtomicBool::new(false);
const SOFT: f32 = 0.25;

pub fn soften(softer: bool) {
    SOFTER.store(softer, Ordering::Relaxed);
}

/// A voice on its way to the speaker.
pub struct Tap<S> {
    voice: S,
    loud: f32,
    slow: Slower,
    piece: Vec<f32>,
}

impl<S: Source> Tap<S> {
    pub fn new(voice: S) -> Self {
        Self { slow: Slower::new(voice.sample_rate().get()), voice, loud: 1.0, piece: Vec::with_capacity(FRAME) }
    }

    fn tell(&mut self) {
        if let Some(played) = PLAYED.lock().as_mut() {
            self.slow.push(&self.piece, |sample| {
                played.push_back(sample);
                #[cfg(feature = "lab")]
                lab::ROOM.lock().push_back(sample);
            });
        }
        self.piece.clear();
    }
}

impl<S: Source> Iterator for Tap<S> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        // Over some 20 ms: at once, it would click.
        let loud = if SOFTER.load(Ordering::Relaxed) { SOFT } else { 1.0 };
        self.loud += (loud - self.loud) * 50.0 / self.voice.sample_rate().get() as f32;
        let sample = self.voice.next().map(|sample| sample * self.loud);
        if let Some(sample) = sample {
            self.piece.push(sample);
        }
        if self.piece.len() == FRAME || (sample.is_none() && !self.piece.is_empty()) {
            self.tell();
        }
        sample
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.voice.size_hint()
    }
}

impl<S: Source> Source for Tap<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.voice.current_span_len()
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.voice.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.voice.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.voice.total_duration()
    }
}

/// The microphone, without the voices of the agents. One at a time.
pub struct Clean {
    canceller: AudioProcessing,
    slow: Slower,
    waiting: VecDeque<f32>,
}

impl Clean {
    /// For a microphone at this rate.
    pub fn new(rate: u32) -> Self {
        let config = Config { echo_canceller: Some(EchoCanceller::default()), ..Default::default() };
        let one = || StreamConfig::new(RATE, 1);
        *PLAYED.lock() = Some(VecDeque::new());
        Self {
            canceller: AudioProcessing::builder().config(config).capture_config(one()).render_config(one()).build(),
            slow: Slower::new(rate),
            waiting: VecDeque::new(),
        }
    }

    /// The same sound at `RATE`, a moment later. It has to be given everything the microphone hears.
    pub fn push(&mut self, sound: &[f32]) -> Result<Vec<f32>> {
        let waiting = &mut self.waiting;
        self.slow.push(sound, |sample| waiting.push_back(sample));
        let mut clean = Vec::new();
        let (mut out, mut nowhere) = ([0.0; FRAME], [0.0; FRAME]);
        while self.waiting.len() >= WAIT + FRAME {
            let mut voices = [0.0; FRAME];
            if let Some(played) = PLAYED.lock().as_mut() {
                let here = played.len().min(FRAME);
                voices.iter_mut().zip(played.drain(..here)).for_each(|(voice, sample)| *voice = sample);
            }
            let heard: Vec<f32> = self.waiting.drain(..FRAME).collect();
            self.canceller.process_render_f32(&[&voices], &mut [&mut nowhere]).map_err(|error| anyhow!("{error:?}"))?;
            self.canceller.process_capture_f32(&[&heard], &mut [&mut out]).map_err(|error| anyhow!("{error:?}"))?;
            clean.extend_from_slice(&out);
        }
        Ok(clean)
    }
}

impl Drop for Clean {
    fn drop(&mut self) {
        *PLAYED.lock() = None;
        soften(false);
    }
}

/// `CLARIM_ROOM=person.wav:1.0`: what a microphone would hear while this person speaks and the agents answer through a
/// speaker this much louder. Nothing is played or recorded.
#[cfg(feature = "lab")]
pub mod lab {
    use super::*;
    use std::time::Instant;

    pub static ROOM: Mutex<VecDeque<f32>> = Mutex::new(VecDeque::new());

    /// Never ends. Starts with the program, and calls `heard` every 10 ms with sound at `RATE`.
    pub fn listen(heard: impl Fn(Vec<f32>)) {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let start = *START.get_or_init(Instant::now);
        let setting = std::env::var("CLARIM_ROOM").unwrap();
        let (path, louder) = setting.rsplit_once(':').unwrap();
        let louder: f32 = louder.parse().unwrap();
        let mut wav = hound::WavReader::open(path).unwrap();
        let rate = wav.spec().sample_rate;
        let said: Vec<f32> = wav.samples::<i16>().map(|s| f32::from(s.unwrap()) / 32768.0).collect();
        let mut person = Vec::new();
        Slower::new(rate).push(&said, |sample| person.push(sample));
        // 40 ms from the speaker to the microphone, with two walls.
        let mut echo = VecDeque::from(vec![0.0; 4 * FRAME]);
        let mut at = start.elapsed().as_millis() as usize / 10;
        loop {
            {
                let mut room = ROOM.lock();
                let here = room.len().min(FRAME);
                echo.extend(room.drain(..here));
                echo.resize(5 * FRAME, 0.0);
            }
            let piece = (0..FRAME).map(|i| {
                let back = echo[i] + 0.4 * echo[i + 63] - 0.3 * echo[i + 137];
                person.get(at * FRAME + i).unwrap_or(&0.0) + back * louder
            });
            heard(piece.collect());
            echo.drain(..FRAME);
            at += 1;
            std::thread::sleep((start + Duration::from_millis(at as u64 * 10)).saturating_duration_since(Instant::now()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;

    fn loud(sound: &[f32]) -> f32 {
        20.0 * (sound.iter().map(|s| s * s).sum::<f32>() / sound.len() as f32).sqrt().max(1e-9).log10()
    }

    /// Noise that comes and goes, as syllables do.
    fn babble(seconds: usize, rate: usize, mut seed: u64) -> Vec<f32> {
        let mut low = 0.0;
        let one = |i: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let noise = (seed >> 40) as f32 / (1u64 << 23) as f32 - 1.0;
            low += (noise - low) * 0.3;
            low * (i as f32 / rate as f32 * 4.0 * std::f32::consts::PI).sin().powi(2) * 0.5
        };
        (0..seconds * rate).map(one).collect()
    }

    #[test]
    fn the_voice_of_an_agent_goes_away_and_the_person_stays() {
        let (agent, person) = (babble(8, 24_000, 7), babble(8, 48_000, 99));
        let sound = |voice: &[f32]| SamplesBuffer::new(1u16.try_into().unwrap(), 24_000.try_into().unwrap(), voice.to_vec());
        // Nobody listens: nothing is kept.
        Tap::new(sound(&agent)).for_each(drop);
        assert!(PLAYED.lock().is_none());

        let mut clean = Clean::new(48_000);
        let mut speaker = Tap::new(sound(&agent));
        // 30 ms from the speaker to the microphone. The speaker takes 20 ms at a time, and the microphone gives 10.
        let echo = |i: usize| i.checked_sub(1440).and_then(|i| agent.get(i / 2)).copied().unwrap_or(0.0) * 0.5;
        let mut out = Vec::new();
        for step in 0..800 {
            if step % 2 == 0 {
                speaker.by_ref().take(480).for_each(drop);
            }
            let heard: Vec<f32> = (step * 480..(step + 1) * 480).map(|i| echo(i) + if step >= 600 { person[i] * 0.5 } else { 0.0 }).collect();
            out.extend(clean.push(&heard).unwrap());
        }
        let part = |from: usize, to: usize| loud(&out[from * RATE as usize..to * RATE as usize]);
        let (alone, with) = (part(4, 5), part(6, 7));
        println!("echo {:.0} dB, left {alone:.0} dB, with the person {with:.0} dB", loud(&agent) - 6.0);
        assert!(alone < loud(&agent) - 6.0 - 25.0, "the echo is still there: {alone}");
        assert!(with > loud(&person) - 6.0 - 10.0, "the person is gone too: {with}");
        drop(clean);
        assert!(PLAYED.lock().is_none());
    }
}
