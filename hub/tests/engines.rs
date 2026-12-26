//! The engines are processes of their own. Without models: what matters here is what happens when one of them fails.
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

/// What `clarim-hub` writes, its record, and how long it took.
fn run(name: &str, args: &[&str], env: &[(&str, &str)]) -> (String, String, Duration) {
    let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("engines-{name}"));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("agents.json"), r#"[{"id": "ana", "name": "Ana", "app": "claude", "session": "s", "voice": {"name": "local-F1"}}]"#).unwrap();
    let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut sound = hound::WavWriter::create(home.join("a.wav"), spec).unwrap();
    (0..16_000).for_each(|_| sound.write_sample(0i16).unwrap());
    sound.finalize().unwrap();

    let start = Instant::now();
    let mut command = Command::new(env!("CARGO_BIN_EXE_clarim-hub"));
    let done = command.args(args).current_dir(&home).env("CLARIM_HOME", &home).env("CLARIM_MODELS", home.join("none")).envs(env.iter().copied()).output();
    let said = String::from_utf8_lossy(&done.unwrap().stderr).into_owned();
    (said, std::fs::read_to_string(home.join("clarim.log")).unwrap_or_default(), start.elapsed())
}

#[test]
fn an_error_crosses_from_the_engine_as_it_is() {
    let (said, log, _) = run("error", &["hear", "a.wav"], &[]);
    assert!(said.contains("The speech model is not on this computer."), "{said}");
    assert!(log.contains("speech model") && !log.contains("engine ear"), "{log}");
}

#[test]
fn one_that_ends_is_replaced_and_asked_again() {
    let (said, log, _) = run("end", &["hear", "a.wav"], &[("CLARIM_FAULT", "end")]);
    assert!(said.contains("The speech model is not on this computer."), "{said}");
    assert!(log.contains("engine ear: ended") && log.contains("failed on purpose"), "{log}");
}

#[test]
fn one_that_hangs_does_not_hold_the_others() {
    let hang = [("CLARIM_FAULT", "hang"), ("CLARIM_PATIENCE", "1")];
    let (said, log, took) = run("hang", &["say", "ana", "Oi."], &hang);
    assert!(log.contains("engine mouth: hung"), "{log}");
    assert!(said.contains("Something failed in Clarim."), "{said}");
    assert!(took < Duration::from_secs(10), "{took:?}");
    if cfg!(target_os = "macos") {
        let (said, log, _) = run("hang-ear", &["hear", "a.wav"], &hang);
        assert!(log.contains("engine ear: hung") && said.contains("The speech model is not on this computer."), "{said} {log}");
    }
}
