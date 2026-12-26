//! A room without sound: an agent speaks through a small speaker while a person calls another one. Writes what the
//! microphone hears after the agent's voice was taken out of it. `clarim-hub wake` says who was called in it.
//!
//! room <agent.wav> <person.wav or -> <out.wav> <speaker louder than the person, in dB> <delay in ms> <clocks apart, in ppm> <bend> [raw]
use clarim_hub::room::{Clean, Tap};
use clarim_hub::vad::RATE;
use rodio::buffer::SamplesBuffer;

const MIC: usize = 48_000;

fn read(path: &str) -> (Vec<f32>, u32) {
    let mut wav = hound::WavReader::open(path).unwrap();
    let rate = wav.spec().sample_rate;
    (wav.samples::<i16>().map(|s| f32::from(s.unwrap()) / 32768.0).collect(), rate)
}

/// Only where there is sound.
fn loud(sound: &[f32]) -> f32 {
    let power = |part: &[f32]| part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32;
    let parts: Vec<f32> = sound.chunks(MIC / 50).map(power).filter(|power| *power > 1e-4).collect();
    (parts.iter().sum::<f32>() / parts.len().max(1) as f32).sqrt()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |index: usize| args[index].parse::<f32>().unwrap();
    let (agent, rate) = read(&args[0]);
    let person = if args[1] == "-" { Vec::new() } else { read(&args[1]).0 };
    let (level, delay, ppm, bend) = (number(3), number(4), f64::from(number(5)), number(6));
    let mut seed = 7u64;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    };
    // A small speaker has no bass, and bends what is loud. Its clock is not the microphone's.
    let step = f64::from(rate) / MIC as f64 * (1.0 + ppm / 1e6);
    let mut low = 0.0;
    let played: Vec<f32> = (0..(agent.len() as f64 / step) as usize)
        .map(|i| {
            let at = i as f64 * step;
            let (index, part) = (at as usize, at.fract() as f32);
            let sample = agent[index] * (1.0 - part) + agent.get(index + 1).unwrap_or(&0.0) * part;
            low += (sample - low) * 0.026;
            ((sample - low) * bend).tanh() / bend.max(1.0)
        })
        .collect();
    // The room: the direct sound, two walls, and a tail that fades 60 dB in 0.35 s.
    let first = (delay / 1000.0 * MIC as f32) as usize;
    let tail = MIC * 35 / 100;
    let mut walls = vec![(first, 1.0), (first + 190, 0.45), (first + 410, -0.35)];
    for i in 0..900 {
        let at = 480 + (i * 7919) % tail;
        walls.push((first + at, noise() * 0.09 * (-6.9 * at as f32 / tail as f32).exp()));
    }
    let long = (played.len() + first + tail).max(person.len());
    let mut echo = vec![0.0; long + tail + 480];
    for (at, much) in walls {
        played.iter().enumerate().for_each(|(i, sample)| echo[at + i] += sample * much);
    }
    let voice = 0.08;
    let echo_much = voice * 10f32.powf(level / 20.0) / loud(&echo).max(1e-6);
    let person_much = if person.is_empty() { 0.0 } else { voice / loud(&person) };
    let heard: Vec<f32> = (0..long).map(|i| (echo[i] * echo_much + person.get(i).unwrap_or(&0.0) * person_much + noise() * 0.0012).clamp(-1.0, 1.0)).collect();

    let mut clean = Clean::new(MIC as u32);
    let mut speaker = Tap::new(SamplesBuffer::new(1u16.try_into().unwrap(), rate.try_into().unwrap(), agent));
    let (mut out, mut taken) = (Vec::new(), 0.0);
    let start = std::time::Instant::now();
    // The microphone gives 512 samples at a time, and the speaker takes as many, not always on time.
    for (index, piece) in heard.chunks(512).enumerate() {
        let late = if index % 7 == 3 { 0.0 } else { 512.0 };
        let now = ((index * 512) as f64 + late) * step;
        speaker.by_ref().take((now - taken) as usize).for_each(drop);
        taken += (now - taken).max(0.0).floor();
        out.extend(clean.push(piece).unwrap());
    }
    println!("{:.2}% of one core", start.elapsed().as_secs_f32() / (long as f32 / MIC as f32) * 100.0);
    let (sound, rate) = if args.get(7).is_some() { (heard, MIC as u32) } else { (out, RATE) };
    let how = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut file = hound::WavWriter::create(&args[2], how).unwrap();
    sound.iter().for_each(|sample| file.write_sample((sample.clamp(-1.0, 1.0) * 32767.0) as i16).unwrap());
    file.finalize().unwrap();
}
