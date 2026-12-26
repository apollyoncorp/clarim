//! Tells a voice from any other sound: Silero VAD 6.3 (MIT, https://github.com/snakers4/silero-vad), inside the program.
use anyhow::{Result, anyhow};
use ort::session::Session;
use ort::value::Tensor;

/// What the detector and the transcription read.
pub const RATE: u32 = 16_000;
/// The model reads this many samples at a time, 32 ms, with the last few of the time before.
const FRAME: usize = 512;
const BEFORE: usize = 64;
/// Seconds of one frame.
pub const STEP: f32 = FRAME as f32 / RATE as f32;
/// From this on, a frame has a voice in it.
pub const SURE: f32 = 0.5;

pub struct Vad {
    model: Session,
    state: Vec<f32>,
    before: Vec<f32>,
    sound: Slower,
    frame: Vec<f32>,
}

/// Brings sound at any rate to `RATE`, piece by piece.
pub struct Slower {
    step: f64,
    /// Sound not read yet, still at the rate it came in, and where the next sample is in it.
    waiting: Vec<f32>,
    at: f64,
}

impl Slower {
    pub fn new(rate: u32) -> Self {
        Self { step: f64::from(rate) / f64::from(RATE), waiting: Vec::new(), at: 0.0 }
    }

    pub fn push(&mut self, sound: &[f32], mut each: impl FnMut(f32)) {
        self.waiting.extend_from_slice(sound);
        // Each sample is the average of the ones it takes the place of.
        while self.at + self.step.max(1.0) <= self.waiting.len() as f64 {
            let (from, to) = (self.at as usize, ((self.at + self.step) as usize).max(self.at as usize + 1));
            each(self.waiting[from..to].iter().sum::<f32>() / (to - from) as f32);
            self.at += self.step;
        }
        let read = (self.at as usize).min(self.waiting.len());
        self.waiting.drain(..read);
        self.at -= read as f64;
    }
}

impl Vad {
    /// For sound at any rate.
    pub fn new(rate: u32) -> Result<Self> {
        let builder = crate::session()?.with_intra_threads(1).map_err(|error| anyhow!("{error}"))?;
        let model = { builder }.commit_from_memory(include_bytes!("silero.onnx"))?;
        Ok(Self { model, state: vec![0.0; 256], before: vec![0.0; BEFORE], sound: Slower::new(rate), frame: Vec::new() })
    }

    /// How sure it is, from 0 to 1, of a voice in each frame that this sound completes.
    pub fn push(&mut self, sound: &[f32]) -> Result<Vec<f32>> {
        let mut samples = Vec::new();
        self.sound.push(sound, |sample| samples.push(sample));
        let mut sure = Vec::new();
        for sample in samples {
            self.frame.push(sample);
            if self.frame.len() == FRAME {
                sure.push(self.read()?);
            }
        }
        Ok(sure)
    }

    fn read(&mut self) -> Result<f32> {
        let mut input = std::mem::take(&mut self.before);
        input.append(&mut self.frame);
        self.before = input[FRAME..].to_vec();
        let output = self.model.run(ort::inputs! {
            "input" => Tensor::from_array((vec![1, input.len() as i64], input))?,
            "state" => Tensor::from_array((vec![2i64, 1, 128], std::mem::take(&mut self.state)))?,
            "sr" => Tensor::from_array((Vec::<i64>::new(), vec![i64::from(RATE)]))?
        })?;
        self.state = output["stateN"].try_extract_tensor::<f32>()?.1.to_vec();
        Ok(output["output"].try_extract_tensor::<f32>()?.1[0])
    }
}

/// Where the voice begins and ends in a whole recording, in samples, with a little room around it. `None` when nobody
/// spoke for at least a quarter of a second.
pub fn voice_in(sound: &[f32], rate: u32) -> Result<Option<(usize, usize)>> {
    let mut vad = Vad::new(rate)?;
    // The last frame would be left out.
    let end = vec![0.0; (STEP * rate as f32) as usize + 1];
    let mut sure = vad.push(sound)?;
    sure.extend(vad.push(&end)?);
    let spoken: Vec<usize> = (0..sure.len()).filter(|i| sure[*i] >= SURE).collect();
    let (Some(first), Some(last)) = (spoken.first(), spoken.last()) else { return Ok(None) };
    if (spoken.len() as f32) * STEP < 0.25 {
        return Ok(None);
    }
    let place = |seconds: f32| ((seconds.max(0.0) * rate as f32) as usize).min(sound.len());
    Ok(Some((place(*first as f32 * STEP - 0.4), place((*last + 1) as f32 * STEP + 0.4))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seconds: f32, rate: u32, level: f32) -> Vec<f32> {
        let mut dice = 1u32;
        (0..(seconds * rate as f32) as usize)
            .map(|_| {
                dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (dice as f32 / u32::MAX as f32 * 2.0 - 1.0) * level
            })
            .collect()
    }

    #[test]
    fn noises_are_not_a_voice() {
        for rate in [16_000, 24_000, 44_100, 48_000] {
            let tone = |note: f32| (0..rate * 2).map(|i| (i as f32 / rate as f32 * note * std::f32::consts::TAU).sin() * 0.3).collect::<Vec<_>>();
            let mut keys = noise(3.0, rate, 0.002);
            for key in 0..12 {
                let at = key * rate as usize / 5;
                keys[at..at + rate as usize / 100].copy_from_slice(&noise(0.01, rate, 0.6)[..rate as usize / 100]);
            }
            for (name, sound) in [
                ("nothing", Vec::new()),
                ("silence", vec![0.0; 50_000]),
                ("fan", noise(3.0, rate, 0.1)),
                ("whistle", tone(1200.0)),
                ("hum", tone(120.0)),
                ("keys", keys),
            ] {
                assert_eq!(voice_in(&sound, rate).unwrap(), None, "{name} at {rate}");
            }
        }
    }

    /// Needs the local voices: `cargo test --release -- --ignored`. Without sound.
    #[test]
    #[ignore]
    fn voices_are_found_where_they_are() {
        for voice in ["M1", "M5", "F1", "F4"] {
            for words in ["Sim.", "Beleza, pode fazer.", "Odin, o que falta para terminar o trabalho de hoje?"] {
                let (rate, spoken) = crate::local::synthesize(words, "pt", voice, 0).unwrap();
                for (level, room) in [(1.0, 0.001), (0.1, 0.001), (0.03, 0.0005), (0.3, 0.01)] {
                    let mut sound = noise(2.0, rate, room);
                    sound.extend(spoken.iter().zip(noise(60.0, rate, room)).map(|(s, n)| s * level + n));
                    sound.extend(noise(2.0, rate, room));
                    let found = voice_in(&sound, rate).unwrap();
                    let (from, to) = (rate as usize * 2, rate as usize * 2 + spoken.len());
                    let right = found.is_some_and(|(a, b)| {
                        a >= from - rate as usize && a <= from + rate as usize / 2 && b <= to + rate as usize && b + rate as usize / 2 >= to
                    });
                    println!(
                        "{voice} {level} {room} {words:?}: {:?} {}",
                        found.map(|(a, b)| (a as f32 / rate as f32, b as f32 / rate as f32, to as f32 / rate as f32)),
                        if right { "" } else { "WRONG" }
                    );
                }
            }
        }
        let (rate, spoken) = crate::local::synthesize("Uma frase para medir o tempo.", "pt", "M1", 0).unwrap();
        let long: Vec<f32> = spoken.iter().cycle().take(rate as usize * 60).copied().collect();
        let start = std::time::Instant::now();
        voice_in(&long, rate).unwrap();
        println!("a minute of sound: {:?}", start.elapsed());
    }
}
