//! Clarim hub: delivers a message to an agent living in Claude, Codex, Muse Code or Orca, waits for the answer,
//! and speaks it with that agent's voice. Everything runs on this computer.
pub mod agents;
pub mod chats;
pub mod codex;
pub mod conversation;
pub mod engine;
pub mod floor;
pub mod hub;
pub mod kokoro;
pub mod lang;
pub mod line;
pub mod local;
pub mod log;
pub mod mcp;
pub mod models;
pub mod muse;
mod numbers;
pub mod orca;
pub mod room;
pub mod rpc;
pub mod settings;
pub mod stt;
#[cfg(unix)]
pub mod terminal;
pub mod typist;
pub mod vad;
pub mod voice;
pub mod wake;
pub mod words;

/// The engine that runs the voices and the voice detector. A process can have only one.
fn engine() -> anyhow::Result<ort::environment::Environment> {
    static ENGINE: std::sync::Mutex<Option<ort::environment::Environment>> = std::sync::Mutex::new(None);
    let mut engine = ENGINE.lock().unwrap();
    if engine.is_none() {
        *engine = Some(ort::init().with_name("clarim").with_telemetry(false).build()?);
    }
    Ok(engine.clone().unwrap())
}

/// Without this, on a Mac the engine hands the voices to CoreML: they take six seconds more to open and four times the
/// memory, to save a tenth of a second in a sentence. https://github.com/pykeio/ort/issues/662
fn session() -> anyhow::Result<ort::session::builder::SessionBuilder> {
    use ort::session::{Session, builder::AutoDevicePolicy};
    Session::builder(&engine()?)?.with_auto_device(AutoDevicePolicy::PreferCPU).map_err(|error| anyhow::anyhow!("{error}"))
}
