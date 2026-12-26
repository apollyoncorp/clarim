# Clarim

[Português](README.pt-BR.md)

Talk out loud to the coding agents you already have open. Each agent is a small face floating on your screen, with its own name, photo and voice. Tap a face, speak, and the answer comes back spoken. Each face is a real chat of yours in Claude Code, Codex, Muse Code or Orca, so nothing starts from zero.

![Two moments of the same screen: you ask Ada how many tests are failing, and Ada answers.](docs/clarim.png)

Clarim is not an assistant and has no model of its own. It carries your words to a chat and reads the answer.

**State:** early. It was made and tested on one Mac with Apple silicon. There is code for Windows that nobody has used yet. There is no Linux version.

## What stays on your computer

| | Where |
|---|---|
| Your voice | Turned into text here, by Whisper. The recording stays in memory and is dropped after that |
| The answer read aloud | Made here, by Supertonic or Kokoro |
| Voices with a Microsoft name (`pt-BR-…Neural`) | Only if you choose one: the text to be read goes to Microsoft |
| The messages | Go to the app the chat lives in, as if you had typed them |

`~/.clarim/clarim.log` keeps what happened and when, never what was said.

## Install (macOS)

It is built for macOS 13.4 or later, and was only used on macOS 27 with Apple silicon. You need [Rust](https://rustup.rs), Xcode's command line tools and `cmake`.

```sh
git clone https://github.com/apollyoncorp/clarim
cd clarim
./bundle.sh
export PATH="$PWD/target/Clarim.app/Contents/MacOS:$PATH"
clarim-hub models
open target/Clarim.app
```

`models` downloads the models once, about 1 GB, and checks each file. They stay in `~/.clarim/models`. The `export` line only lasts in that terminal. To keep the command, write it in your shell's profile with the whole path.

## Your first agent

In a terminal, in the folder of a project:

```sh
clarim-hub claude --as Ada
```

This is the Claude Code you already have, with your account and your settings, and a face called Ada shows up on the screen. What you would write after `claude` goes after the name. Next time, the same command gives the face to the new chat.

## Chats that are already open

```sh
clarim-hub chats
clarim-hub add "Ada" codex 0199f3c2-… local-F4
```

`chats` lists what is open: whether it can receive a message now, the app, the session, the folder and the name. The voices of this computer go from `local-M1` to `local-M5` and from `local-F1` to `local-F5`. A photo is optional: `~/.clarim/photos/<id>.jpg`.

Codex, Muse Code and Orca need nothing else. The Codex desktop app keeps each conversation it opens to itself: to talk to one of those, quit that app first. In Orca, the agent has to be open as a chat, not as a terminal. A chat in the Claude app needs the mod, which lets it receive what you say:

```sh
claude plugin install clarim --marketplace apollyoncorp/clarim
```

## Use

- **Tap** a face, or Option + its number, and speak. Tap again to send. If you do not, it sends by itself after ten seconds of silence.
- **Hold** it, and it sends when you let go.
- Speaking to anyone silences whoever is talking.
- You can change your mind while an agent works. In Claude Code and in Codex, what you say reaches it between two steps of the task, not after the end.
- The menu turns the texts, the reading aloud and calling by name on or off. Calling by name listens all the time, and is off at first.

Clarim follows the language of your system. To choose another, write `"language": "pt"` in `~/.clarim/settings.json`. The screen speaks English and Portuguese.

On a Mac whose keyboard writes a symbol such as @, # or [ with Option + number, the keys are Control + Option + number. To choose others, write `"keys": "Ctrl+Alt"` in the same file and open Clarim again.

If it mishears names you use a lot, of products or people, write them in the same file: `"words": ["Kubernetes", "Yara"]`. Keep the list short, with names only.

To make an agent talk faster or slower, write `"rate"` in its `"voice"`, in `~/.clarim/agents.json`. It is in percent: `20` is a fifth faster. The voices of this computer go from `-30` to `40`.

## Remove

Quit Clarim (`killall clarim`), delete `Clarim.app` and the folder `~/.clarim`, which also holds the models, and run `claude plugin uninstall clarim`. Your chats are not touched. If you built it with `CLARIM_KEEP_KEY=1`, the beginning of `sign.sh` says how to remove the key.

## Agents talking to each other

`clarim-hub mcp --agent <id>` is an MCP server with which an agent sends a message to another one and reads the answer.

## Safety

- A message from another agent, or from a program with `clarim-hub send`, begins by saying who sent it and that it is not you. In a terminal, in Codex, in Muse Code and in Orca that text is the only difference from a message you typed.
- Every chat is told that speech does not approve publishing, merging, deleting, spending or sending. This is an instruction to the model, not a lock: the permissions of each app still decide what it can do.
- The local door listens only on 127.0.0.1 and asks for a token that only your user can read. A program you run can read it too, and write to the chats that are in Clarim.
- A message to Orca goes through its `orca` command, so the list of processes shows the text while it is sent.

To report a problem: [SECURITY.md](SECURITY.md).

## Develop

```sh
cargo test --release
```

`hub/` has everything without a screen. `floor.rs` decides who speaks and who listens, and has no microphone or clock in it, so its rules are tested with thousands of invented conversations. `desktop/` is the window, in Tauri. `mods/clarim/` is the piece that goes in the Claude chat.

To test with real chats and no sound, `cargo run --release --example person` stands for the person: each line you type, such as `{"id": 1, "to": "ada", "text": "hi"}`, is what was said, and the answer comes back as a line. Give it its own folder with `CLARIM_HOME`, so it does not touch your agents.

## Licence

[MIT](LICENSE). What Clarim uses from others is in [THIRD-PARTY.md](THIRD-PARTY.md), each with its own licence.
