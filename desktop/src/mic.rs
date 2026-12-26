//! The microphone is open between `start` and `finish`, and for as long as a `listen` lives.
use anyhow::{Context, Result, ensure};
use clarim_hub::lang::Say;
use clarim_hub::vad::{self, RATE, SURE, Slower, Vad};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// An open microphone gives sound all the time. After this long without any, it is gone.
const DEAF: Duration = Duration::from_secs(3);
/// A microphone that goes, because it was unplugged or the system lost it, is replaced this many times in a recording.
const TRIES: u32 = 3;
/// People let go of the key on the last syllable. If a voice was heard this recently, the microphone stays as long again.
const TAIL: Duration = Duration::from_millis(300);

pub struct Recording {
    /// `true` to finish, `false` to forget.
    stop: mpsc::Sender<bool>,
    thread: JoinHandle<Result<Vec<f32>>>,
}

/// `on_voice` is told of each piece of a voice, and `on_failure`, at once, when the microphone does not open or stops.
pub fn start(
    on_level: impl Fn(f32) + Send + 'static,
    on_voice: impl Fn() + Send + 'static,
    on_failure: impl FnOnce(&anyhow::Error) + Send + 'static,
) -> Recording {
    start_with(Open::new, on_level, on_voice, on_failure)
}

fn start_with(
    open: impl Fn() -> Open + Send + 'static,
    on_level: impl Fn(f32) + Send + 'static,
    on_voice: impl Fn() + Send + 'static,
    on_failure: impl FnOnce(&anyhow::Error) + Send + 'static,
) -> Recording {
    let (stop, stopped) = mpsc::channel();
    let record = move || -> Result<Vec<f32>> {
        let mut vad = Vad::new(RATE)?;
        let mut samples = Vec::new();
        let mut microphone = open();
        let mut slow = None;
        let (mut last, mut tries) = (Instant::now(), 1);
        let (mut voice, mut end): (Option<Instant>, Option<Instant>) = (None, None);
        loop {
            match stopped.try_recv() {
                Ok(true) => end = Some(if voice.is_some_and(|when| when.elapsed() < TAIL) { Instant::now() + TAIL } else { Instant::now() }),
                Err(mpsc::TryRecvError::Empty) => {}
                _ => return Ok(Vec::new()),
            }
            if end.is_some_and(|end| Instant::now() >= end) {
                return Ok(samples);
            }
            let lost = match microphone.sound.recv_timeout(Duration::from_millis(20)) {
                Ok(Ok((rate, mono))) => {
                    last = Instant::now();
                    on_level(level(&mono));
                    let from = samples.len();
                    slow.get_or_insert_with(|| Slower::new(rate)).push(&mono, |sample| samples.push(sample));
                    for _ in vad.push(&samples[from..])?.into_iter().filter(|sure| *sure >= SURE) {
                        voice = Some(last);
                        on_voice();
                    }
                    continue;
                }
                Ok(Err(error)) => error,
                Err(_) if last.elapsed() < DEAF => continue,
                Err(_) => Say::MicrophoneStopped.into(),
            };
            // What was said before the change of microphone stays.
            if !cfg!(test) {
                clarim_hub::log::write(&format!("microphone: {lost:#}. Try {tries} of {TRIES}."));
            }
            if tries == TRIES {
                return Err(lost);
            }
            std::thread::sleep(Duration::from_millis(200));
            (microphone, slow, last, tries) = (open(), None, Instant::now(), tries + 1);
        }
    };
    Recording { stop, thread: std::thread::spawn(move || record().inspect_err(on_failure)) }
}

/// The system can take forever to open or to close a microphone, so that happens on a thread nobody waits for.
/// It closes when this is dropped.
struct Open {
    sound: mpsc::Receiver<Result<(u32, Vec<f32>)>>,
    _hold: mpsc::Sender<()>,
}

impl Open {
    fn new() -> Self {
        let (hold, held) = mpsc::channel::<()>();
        let (heard, sound) = mpsc::channel();
        std::thread::spawn(move || {
            let (heard, lost) = (heard.clone(), heard);
            let failed = lost.clone();
            let stream = microphone().and_then(|device| {
                listen(&device, move |rate, mono| drop(heard.send(Ok((rate, mono)))), move |error| drop(lost.send(Err(error.context(Say::MicrophoneStopped)))))
            });
            match stream {
                Ok(_open) => drop(held.recv()),
                Err(error) => drop(failed.send(Err(error))),
            }
        });
        Self { sound, _hold: hold }
    }
}

pub fn level(sound: &[f32]) -> f32 {
    (sound.iter().map(|s| s * s).sum::<f32>() / sound.len().max(1) as f32).sqrt()
}

/// Gives the sound of a microphone, in one channel, with its rate, until the stream is dropped. `on_loss` is told when
/// no more sound will come.
pub fn listen(
    device: &cpal::Device,
    on_sound: impl Fn(u32, Vec<f32>) + Send + 'static,
    on_loss: impl Fn(anyhow::Error) + Send + 'static,
) -> Result<(cpal::Stream, u32)> {
    let config = device.default_input_config()?;
    let (rate, channels) = (config.sample_rate(), usize::from(config.channels()));
    let stream = device.build_input_stream(
        config.into(),
        move |data: &[f32], _: &_| on_sound(rate, data.chunks(channels).map(|frame| frame.iter().sum::<f32>() / channels as f32).collect()),
        move |error: cpal::Error| match error.kind() {
            // The stream goes on after these.
            cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::DeviceChanged => {}
            _ => on_loss(error.into()),
        },
        None,
    )?;
    stream.play()?;
    Ok((stream, rate))
}

/// The microphone chosen in the system, except a Bluetooth one: opening it drops the headset to telephone quality
/// and leaves it mute for seconds afterwards. The computer's own microphone listens instead, where there is one. With
/// the lid closed that one is deaf, and it is the other way around.
pub fn microphone() -> Result<cpal::Device> {
    let host = cpal::default_host();
    let device = host.default_input_device().ok_or(Say::NoMicrophone)?;
    let kind = kind(&device);
    let better = if kind == Kind::Other {
        kind
    } else if crate::lid::closed() {
        Kind::Wireless
    } else {
        Kind::Own
    };
    if better != kind
        && let Some(better) = host.input_devices()?.find(|device| self::kind(device) == better)
    {
        return Ok(better);
    }
    Ok(device)
}

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Own,
    Wireless,
    Other,
}

fn kind(device: &cpal::Device) -> Kind {
    if clarim_hub::voice::wireless(device) {
        Kind::Wireless
    } else if device.id().is_ok_and(|id| id.to_string().ends_with("BuiltInMicrophoneDevice")) {
        Kind::Own
    } else {
        Kind::Other
    }
}

/// Why a microphone gives only zeros, which no open one does: they have a little noise even in silence.
pub fn deaf() -> Say {
    let own = || microphone().is_ok_and(|device| kind(&device) == Kind::Own);
    if crate::lid::closed() && own() { Say::LidClosed } else { Say::MicrophoneSilent }
}

impl Recording {
    pub fn cancel(self) {
        let _ = self.stop.send(false);
    }

    /// Blocking. Only the part with a voice, at `RATE`. `None` when there is none: out of silence, the transcription
    /// makes words nobody said.
    pub fn finish(self) -> Result<Option<Vec<f32>>> {
        let _ = self.stop.send(true);
        let samples = self.thread.join().ok().context("the microphone broke")??;
        ensure!(samples.iter().any(|sample| *sample != 0.0), deaf());
        Ok(vad::voice_in(&samples, RATE)?.map(|(from, to)| samples[from..to].to_vec()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clarim_hub::voice::{Audio, play};

    /// A microphone without a computer: each piece after its wait, in milliseconds. `None` is the end of it.
    fn fake(pieces: Vec<(u64, Option<Vec<f32>>)>) -> Open {
        let ((hold, held), (heard, sound)) = (mpsc::channel::<()>(), mpsc::channel());
        std::thread::spawn(move || {
            for (wait, piece) in pieces {
                std::thread::sleep(Duration::from_millis(wait));
                let _ = heard.send(piece.map(|piece| (RATE, piece)).context(Say::MicrophoneStopped));
            }
            let _ = held.recv();
        });
        Open { sound, _hold: hold }
    }

    fn with(microphones: Vec<Vec<(u64, Option<Vec<f32>>)>>) -> (Recording, mpsc::Receiver<String>) {
        let (failed, failure) = mpsc::channel();
        let microphones = std::cell::RefCell::new(microphones.into_iter());
        let open = move || fake(microphones.borrow_mut().next().unwrap_or_default());
        (start_with(open, |_| {}, || {}, move |error| drop(failed.send(error.to_string()))), failure)
    }

    #[test]
    fn a_microphone_that_goes_is_replaced_and_nothing_is_lost() {
        let (recording, failure) = with(vec![vec![(0, Some(vec![0.1; 100])), (50, None)], vec![(300, Some(vec![0.2; 50]))]]);
        std::thread::sleep(Duration::from_millis(1000));
        recording.stop.send(true).unwrap();
        let samples = recording.thread.join().unwrap().unwrap();
        assert_eq!((samples.len(), samples[0], samples[149]), (150, 0.1, 0.2));
        assert!(failure.try_recv().is_err());
    }

    #[test]
    fn a_microphone_that_never_opens_is_said_and_never_waited_for() {
        let begin = Instant::now();
        let (recording, failure) = with(vec![]);
        assert_eq!(failure.recv_timeout(Duration::from_secs(12)).unwrap(), Say::MicrophoneStopped.to_string());
        assert!(begin.elapsed() > DEAF * TRIES && recording.finish().is_err());
        // Given up on before that, it ends at once.
        let (recording, _failure) = with(vec![]);
        let begin = Instant::now();
        assert!(recording.finish().is_err() && begin.elapsed() < Duration::from_secs(1));
    }

    /// Needs the local voices. Without sound.
    #[test]
    #[ignore]
    fn the_last_syllable_is_kept() {
        let (rate, spoken) = clarim_hub::local::synthesize("Pode fazer agora, por favor.", "pt", "M1", 0).unwrap();
        let mut said = Vec::new();
        Slower::new(rate).push(&spoken, |sample| said.push(sample));
        let piece = RATE as usize / 50;
        let sound = said.chunks(piece).map(|piece| (20, Some(piece.to_vec()))).collect();
        let (recording, _failure) = with(vec![sound]);
        std::thread::sleep(Duration::from_millis(900));
        let begin = Instant::now();
        recording.stop.send(true).unwrap();
        let kept = recording.thread.join().unwrap().unwrap().len();
        println!("kept {:.2} s, {:.0?} after letting go", kept as f32 / RATE as f32, begin.elapsed());
        assert!(begin.elapsed() >= TAIL);
    }

    /// Needs a microphone and a speaker: `cargo test --release -- --ignored --nocapture`. Without sound.
    #[test]
    #[ignore]
    fn speaks_right_after_listening() {
        println!("microphone: {}", microphone().unwrap().id().unwrap());
        for wait in [0, 1000, 3000] {
            let recording = start(|_| {}, || {}, |_| {});
            std::thread::sleep(Duration::from_millis(1500));
            println!("listened: {:?}", recording.finish().map(|voice| voice.map(|sound| sound.len())));
            std::thread::sleep(Duration::from_millis(wait));
            let audio = Audio { rate: 24_000, samples: vec![0.1; 48_000] };
            let start = Instant::now();
            let played = play(&audio, 0.0, &Default::default());
            println!("after {wait} ms: {played:?} in {:.1?}, for 2 s of sound", start.elapsed());
        }
    }

    #[test]
    #[ignore]
    fn how_long_the_microphone_takes_to_open() {
        for _ in 0..6 {
            let begin = Instant::now();
            let (sound, heard) = mpsc::channel();
            let device = microphone().unwrap();
            let found = begin.elapsed();
            let (stream, rate) = listen(&device, move |_, mono| _ = sound.send(mono.len()), |_| {}).unwrap();
            let opened = begin.elapsed();
            let first = heard.recv_timeout(Duration::from_secs(5)).unwrap();
            let sounding = begin.elapsed();
            let begin = Instant::now();
            drop(stream);
            println!("found {found:.0?}, opened {opened:.0?}, first sound {sounding:.0?} ({first} samples at {rate}), closed in {:.0?}", begin.elapsed());
            std::thread::sleep(Duration::from_millis(700));
        }
    }
}
