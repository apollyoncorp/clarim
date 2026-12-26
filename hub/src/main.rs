use anyhow::{Context, Result, bail, ensure};
use clarim_hub::wake::{Do, Wake};
use clarim_hub::{agents, engine, hub::Hub, mcp, models, voice};
use serde_json::json;

const HELP: &str = "Talk to your agents by voice.

  clarim-hub claude [--as <agent>] [the options of claude]
      Opens Claude Code in this terminal, with a face in Clarim.
  clarim-hub chats
      Lists the chats that are open.
  clarim-hub add <name> <claude|codex|muse|orca> <session> [voice]
      Gives a face to a chat that is open.
  clarim-hub remove <agent>
      Takes the face away. The chat stays.
  clarim-hub send <agent> <text>
      Writes to an agent and prints its answer.
  clarim-hub say <agent> <text> [file.wav]
      Reads a text with the agent's voice, aloud or to a file.
  clarim-hub models [kokoro]
      Downloads what hears and speaks on this computer.

For other programs and for tests:

  clarim-hub mcp --agent <id>
  clarim-hub serve
  clarim-hub hear <file.wav>
  clarim-hub wake <file.wav>";

fn read(wav: &str) -> Result<(Vec<f32>, u32)> {
    let mut reader = hound::WavReader::open(wav)?;
    ensure!(reader.spec().channels == 1 && reader.spec().bits_per_sample == 16, "only a WAV of one channel and 16 bits");
    let sound = reader.samples::<i16>().map(|s| s.map(|s| f32::from(s) / 32768.0)).collect::<Result<_, _>>()?;
    Ok((sound, reader.spec().sample_rate))
}

fn main() -> Result<()> {
    engine::start();
    let result = run();
    engine::close();
    result
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] | ["help" | "--help" | "-h"] => {
            println!("{HELP}");
            Ok(())
        }
        ["--version" | "-V"] => {
            println!("clarim-hub {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["serve"] => tokio::runtime::Runtime::new()?.block_on(Hub::default().serve()),
        ["mcp", "--agent", agent] => mcp::run(agent),
        #[cfg(unix)]
        ["claude", ..] => {
            let code = clarim_hub::terminal::run(&args[1..])?;
            std::process::exit(code)
        }
        #[cfg(not(unix))]
        ["claude", ..] => bail!("in the terminal, Clarim only works on Mac and Linux for now"),
        #[cfg(unix)]
        ["claude-hook", door] => clarim_hub::terminal::hook(door),
        ["chats"] => {
            // Clarim knows which Claude chats are calling in. Without it, none is.
            let chats = match mcp::request("chats", None) {
                Ok(chats) => chats,
                Err(_) => json!(tokio::runtime::Runtime::new()?.block_on(clarim_hub::chats::open(&Hub::default()))),
            };
            for chat in chats.as_array().into_iter().flatten() {
                // A chat can have any name, and this terminal would obey what is hidden in it.
                let word = |key: &str| chat[key].as_str().unwrap_or_default().chars().filter(|c| !c.is_control()).take(50).collect::<String>();
                println!("{}\t{}\t{}\t{}\t{}", if chat["ready"] == true { "ready" } else { "off" }, word("app"), word("session"), word("place"), word("name"));
            }
            Ok(())
        }
        ["add", name, app, session, ref voice @ ..] => {
            ensure!(["claude", "codex", "muse", "orca"].contains(&app), "{app} is not one of claude, codex, muse and orca");
            let voice = voice.first().unwrap_or(&"");
            ensure!(
                voice.is_empty() || voice::exists(voice),
                "there is no voice called {voice}. The ones of this computer go from local-M1 to local-M5 and from local-F1 to local-F5"
            );
            let voice = json!({"name": voice});
            let agent = agents::keep(serde_json::from_value(json!({"id": "", "name": name, "app": app, "session": session, "voice": voice}))?)?;
            println!("{} is on the list as {}", agent.name, agent.id);
            Ok(())
        }
        ["remove", agent] => agents::remove(agent),
        ["send", agent, text] => {
            let mut reply = mcp::request("send", Some(json!({"to": agent, "text": text, "wait_ms": 45_000})))?;
            while reply["status"] == "working" {
                reply = mcp::request("answer", Some(json!({"ticket": reply["ticket"], "wait_ms": 45_000})))?;
            }
            println!("{}", reply["answer"].as_str().unwrap_or_default());
            Ok(())
        }
        ["models", ref more @ ..] => {
            let set = if more == ["kokoro"] { models::KOKORO } else { models::NEEDED };
            let mut last = 0;
            models::download(set, |here, all| {
                let percent = here * 100 / all;
                if percent != last {
                    last = percent;
                    eprint!("\r{percent}% of {} MB", all / 1_000_000);
                }
            })?;
            println!("\rThe models are in {}", models::folder().display());
            Ok(())
        }
        ["hear", wav] => {
            let (sound, rate) = read(wav)?;
            println!("{}", engine::hear(&sound, rate, false)?);
            Ok(())
        }
        ["wake", wav] => {
            // What Clarim would do on hearing this, without doing it.
            let (sound, rate) = read(wav)?;
            let list = agents::strict()?;
            let mut wake = Wake::new(rate)?;
            for chunk in sound.chunks(512) {
                let mut todo = wake.push(chunk);
                while !todo.is_empty() {
                    match todo.remove(0) {
                        Do::Check { phrase, whole, sound } => {
                            let text = engine::hear(&sound, rate, true)?;
                            println!("  heard: {text}");
                            todo.extend(wake.checked(phrase, whole, &text, &list));
                        }
                        Do::Hear { id, sound, .. } => println!("REQUEST {id}: {}", engine::hear(&sound, rate, false)?),
                        Do::Ask { id, text } => println!("REQUEST {id}: {text}"),
                        other => println!("{other:?}"),
                    }
                }
            }
            Ok(())
        }
        ["say", agent, text, ref file @ ..] => {
            let list = agents::strict()?;
            let agent = list.iter().find(|a| a.is(agent)).with_context(|| format!("there is no agent called {agent}"))?;
            let audio = voice::synthesize(&voice::speakable(text), &agent.voice)?;
            match file.first() {
                Some(path) => voice::save(&audio, path.as_ref()),
                None => voice::play(&audio, 1.0, &Default::default()),
            }
        }
        _ => bail!("this is not a command, or something is missing in it. To see all of them: clarim-hub --help"),
    }
}
