//! The models that hear and speak on this computer. They are too large to come with the program: each one is downloaded
//! once from whoever publishes it, and only used if it is exactly the file it should be.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `CLARIM_MODELS`, or `~/.clarim/models`.
pub fn folder() -> PathBuf {
    std::env::var_os("CLARIM_MODELS").map_or_else(|| crate::agents::home().join("models"), Into::into)
}

pub struct Model {
    /// Where it stays, inside the folder.
    pub path: &'static str,
    from: &'static str,
    pub size: u64,
    sha256: &'static str,
}

/// Whisper large-v3-turbo (MIT), for what the person says.
pub const SPEECH: &str = "whisper/ggml-large-v3-turbo-q5_0.bin";

macro_rules! whisper {
    ($name:literal) => {
        concat!("https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/", $name)
    };
}
macro_rules! supertonic {
    ($name:literal, $size:literal, $sha256:literal) => {
        Model {
            path: concat!("supertonic-3/", $name),
            from: concat!("https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/", $name),
            size: $size,
            sha256: $sha256,
        }
    };
}
macro_rules! kokoro {
    ($name:literal, $size:literal, $sha256:literal) => {
        Model {
            path: concat!("kokoro/", $name),
            from: concat!("https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/", $name),
            size: $size,
            sha256: $sha256,
        }
    };
}

/// What Clarim needs: Whisper, and the ten voices of Supertonic 3 (OpenRAIL-M, whose text comes along).
pub const NEEDED: &[Model] = &[
    Model {
        path: SPEECH,
        from: whisper!("ggml-large-v3-turbo-q5_0.bin"),
        size: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    },
    supertonic!("LICENSE", 15_007, "0d944a9110fed9a9602d60e0423a272903e7bd21ab060490774efc77c2275e9f"),
    supertonic!("onnx/duration_predictor.onnx", 3_700_147, "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db"),
    supertonic!("onnx/text_encoder.onnx", 36_416_150, "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff"),
    supertonic!("onnx/tts.json", 8_253, "42078d3aef1cd43ab43021f3c54f47d2d75ceb4e75f627f118890128b06a0d09"),
    supertonic!("onnx/unicode_indexer.json", 277_676, "9bf7346e43883a81f8645c81224f786d43c5b57f3641f6e7671a7d6c493cb24f"),
    supertonic!("onnx/vector_estimator.onnx", 256_534_781, "883ac868ea0275ef0e991524dc64f16b3c0376efd7c320af6b53f5b780d7c61c"),
    supertonic!("onnx/vocoder.onnx", 101_424_195, "085de76dd8e8d5836d6ca66826601f615939218f90e519f70ee8a36ed2a4c4ba"),
    supertonic!("voice_styles/F1.json", 292_046, "bbdec6ee00231c2c742ad05483df5334cab3b52fda3ba38e6a07059c4563dbc2"),
    supertonic!("voice_styles/F2.json", 292_423, "7c722c6a72707b1a77f035d67f0d1351ba187738e06f7683e8c72b1df3477fc6"),
    supertonic!("voice_styles/F3.json", 290_794, "12f6ef2573baa2defa1128069cb59f203e3ab67c92af77b42df8a0e3a2f7c6ab"),
    supertonic!("voice_styles/F4.json", 291_808, "c2fa764c1225a76dfc3e2c73e8aa4f70d9ee48793860eb34c295fff01c2e032b"),
    supertonic!("voice_styles/F5.json", 291_479, "45966e73316415626cf41a7d1c6f3b4c70dbc1ba2bee5c1978ef0ce33244fc8d"),
    supertonic!("voice_styles/M1.json", 291_748, "e35604687f5d23694b8e91593a93eec0e4eca6c0b02bb8ed69139ab2ea6b0a5b"),
    supertonic!("voice_styles/M2.json", 292_055, "b76cbf62bac707c710cf0ae5aba5e31eea1a6339a9734bfae33ab98499534a50"),
    supertonic!("voice_styles/M3.json", 290_198, "ea1ac35ccb91b0d7ecad533a2fbd0eec10c91513d8951e3b25fbba99954e159b"),
    supertonic!("voice_styles/M4.json", 291_522, "ca8eefad4fcd989c9379032ff3e50738adc547eeb5e221b82593a6d7b3bac303"),
    supertonic!("voice_styles/M5.json", 291_469, "dd22b92740314321f8ae11c5e87f8dd60d060f15dd3a632b5adf77f471f77af2"),
];

/// More voices, for whoever wants them: Kokoro (Apache-2.0). It also needs the program espeak-ng.
pub const KOKORO: &[Model] = &[
    kokoro!("kokoro-v1.0.onnx", 325_532_387, "7d5df8ecf7d4b1878015a32686053fd0eebe2bc377234608764cc0ef3636a6c5"),
    kokoro!("voices-v1.0.bin", 28_214_398, "bca610b8308e8d99f32e6fe4197e7ec01679264efed0cac9140fe9c29f1fbf7d"),
];

/// The ones that are not on this computer, by name and size. What they contain was checked when they arrived.
pub fn missing(models: &'static [Model]) -> Vec<&'static Model> {
    let folder = folder();
    models.iter().filter(|model| std::fs::metadata(folder.join(model.path)).map_or(true, |file| file.len() != model.size)).collect()
}

/// Blocking. Downloads what is missing, from where it stopped last time. `progress` receives how much of all of it is
/// here, and how much it is.
pub fn download(models: &'static [Model], mut progress: impl FnMut(u64, u64)) -> Result<()> {
    let missing = missing(models);
    let all: u64 = missing.iter().map(|model| model.size).sum();
    let mut before = 0;
    for model in missing {
        // A connection that drops many times in the middle of half a gigabyte is common. It only gives up when nothing more comes.
        let (mut most, mut tries) = (0, 0);
        loop {
            let mut came = 0;
            let Err(error) = fetch(model.from, &folder().join(model.path), model, |here| {
                came = here;
                progress(before + here, all);
            }) else {
                break;
            };
            if came > most {
                (most, tries) = (came, 0);
            }
            let Some(wait) = [2, 5, 15].get(tries) else {
                return Err(error.context(format!("downloading {}", model.path)));
            };
            tries += 1;
            std::thread::sleep(Duration::from_secs(*wait));
        }
        before += model.size;
    }
    Ok(())
}

/// A file that nobody else has while this one does. Without letting go by hand, a program that was being started at that
/// moment could hold it a little longer.
struct Alone(File);

impl Alone {
    fn open(path: &Path) -> Result<Self> {
        // Not with `append`: Windows does not let a file opened that way be emptied.
        let file = File::options().create(true).truncate(false).read(true).write(true).open(path)?;
        ensure!(file.try_lock().is_ok(), "it is already being downloaded by another Clarim");
        Ok(Self(file))
    }

    fn empty(&mut self) -> std::io::Result<()> {
        self.0.set_len(0)?;
        self.0.rewind()
    }
}

impl Drop for Alone {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn fetch(from: &str, path: &Path, model: &Model, mut progress: impl FnMut(u64)) -> Result<()> {
    std::fs::create_dir_all(path.parent().context("a model has a folder")?)?;
    let part = PathBuf::from(format!("{}.part", path.display()));
    let (mut sum, mut here) = (Sha256::new(), 0);
    let mut buffer = vec![0; 1 << 16];
    // Two at the same time would write in the middle of each other.
    let mut file = Alone::open(&part)?;
    loop {
        let count = file.0.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        sum.update(&buffer[..count]);
        here += count as u64;
    }
    if here > model.size {
        file.empty()?;
        (sum, here) = (Sha256::new(), 0);
    }
    if here < model.size {
        let mut call = ureq::get(from)
            .config()
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            // It continues from there. This is how long a connection that stopped, without closing, is waited for.
            .timeout_recv_body(Some(Duration::from_secs(5 * 60)))
            .build();
        if here > 0 {
            call = call.header("range", format!("bytes={here}-"));
        }
        let answer = call.call()?;
        // Whoever does not know how to continue sends it all again.
        if answer.status() != 206 {
            file.empty()?;
            (sum, here) = (Sha256::new(), 0);
        }
        // Never more than it should have, whatever comes.
        let mut body = answer.into_body().into_reader().take(model.size - here);
        loop {
            let count = body.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            file.0.write_all(&buffer[..count])?;
            sum.update(&buffer[..count]);
            here += count as u64;
            progress(here);
        }
        file.0.sync_all()?;
    }
    ensure!(here == model.size, "it stopped at {here} of {} bytes", model.size);
    drop(file);
    let sum: String = sum.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if sum != model.sha256 {
        std::fs::remove_file(&part)?;
        anyhow::bail!("the file that came is not the one expected");
    }
    Ok(std::fs::rename(part, path)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Serves `body` once per answer: how many bytes to send before closing, and whether it knows how to continue.
    fn serve(body: &'static [u8], answers: Vec<(usize, bool)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/file", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for (send, continues) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut asked = Vec::new();
                let mut byte = [0];
                while !asked.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    asked.push(byte[0]);
                }
                let asked = String::from_utf8(asked).unwrap().to_lowercase();
                let from = asked.split("bytes=").nth(1).and_then(|rest| rest.split('-').next()?.parse().ok()).filter(|_| continues).unwrap_or(0);
                let status = if from > 0 { "206 Partial Content" } else { "200 OK" };
                let rest = &body[from..];
                write!(stream, "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", rest.len()).unwrap();
                stream.write_all(&rest[..send.min(rest.len())]).unwrap();
            }
        });
        address
    }

    #[test]
    fn a_download_continues_and_only_the_right_file_stays() {
        let path = std::env::temp_dir().join(format!("clarim-models-{}/file", uuid::Uuid::new_v4()));
        let part = PathBuf::from(format!("{}.part", path.display()));
        let model = Model { path: "", from: "", size: 10, sha256: "84d89877f0d4041efb6bf91a16f0248f2fd573e6af05c19f96bedb9f882f7882" };
        // It drops at 4 bytes, continues, and is whole.
        let from = serve(b"0123456789", vec![(4, true), (10, true)]);
        assert!(fetch(&from, &path, &model, |_| {}).is_err());
        assert_eq!(std::fs::read(&part).unwrap(), b"0123");
        let mut seen = 0;
        fetch(&from, &path, &model, |here| seen = here).unwrap();
        assert_eq!((std::fs::read(&path).unwrap(), seen, part.exists()), (b"0123456789".to_vec(), 10, false));
        // Somebody else is at it.
        std::fs::remove_file(&path).unwrap();
        let other = Alone::open(&part).unwrap();
        assert!(fetch("http://127.0.0.1:1", &path, &model, |_| {}).unwrap_err().to_string().contains("another Clarim"));
        drop(other);
        // Another one that cannot continue starts again.
        std::fs::write(&part, "01").unwrap();
        fetch(&serve(b"0123456789", vec![(10, false)]), &path, &model, |_| {}).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"0123456789");
        // One of the right size with something else inside is thrown away.
        std::fs::remove_file(&path).unwrap();
        assert!(fetch(&serve(b"9876543210", vec![(10, true)]), &path, &model, |_| {}).is_err());
        assert!(!path.exists() && !part.exists());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn every_model_has_its_sum() {
        for model in NEEDED.iter().chain(KOKORO) {
            assert!(model.sha256.len() == 64 && model.size > 0, "{}", model.path);
        }
    }
}
