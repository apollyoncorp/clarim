//! Orca (https://github.com/stablyai/orca): a message to an agent open there as a chat, on this computer or on another
//! one paired with it, through Orca's own `orca` command. Orca keeps a receipt of each message, so nothing is sent twice.
use crate::hub::Early;
use crate::lang::Say;
use crate::rpc::{app, find};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::process::Stdio;
use tokio::process::Command;
use tokio::sync::mpsc::UnboundedSender;

/// `host` is the paired computer the agent is on, by its name in Orca.
pub async fn ask(agent: &str, host: Option<&str>, text: &str, early: Option<UnboundedSender<Early>>) -> Result<String> {
    let tell = |what| drop(early.as_ref().map(|early| early.send(what)));
    let place = host.map(|host| format!("--environment={host}"));
    let run = async |args: &[String]| run(args.iter().chain(&place)).await;

    let id = format!("--id={agent}");
    let sent = run(&["send".into(), id.clone(), format!("--text={text}")]).await?;
    if sent["status"] != "accepted" {
        bail!("Orca did not take the message: {}", sent["message"].as_str().unwrap_or("no reason given"));
    }
    let receipt = sent["receipt"]["requestId"].as_str().context("Orca gave no receipt")?.to_owned();
    let mut queued = sent["receipt"]["delivery"] == "admitted_queued";
    tell(if queued { Early::Queued } else { Early::Began });

    let mut blocked = false;
    loop {
        let wait = run(&["wait".into(), format!("--request-id={receipt}"), "--timeout=20".into()]).await?;
        match wait["status"].as_str() {
            Some("done") => match wait["outcome"].as_str() {
                Some("success") => break,
                Some("cancellation") => bail!(Say::StoppedInChat),
                _ => bail!("the turn failed in Orca"),
            },
            Some("timed_out") => {
                if queued && wait["stage"] != "queued" {
                    queued = false;
                    tell(Early::Began);
                }
                // Once each time it stops, and never as an answer: the approval itself is given in Orca.
                let waits = wait["blockedOn"].is_string();
                if waits && !blocked {
                    tell(Early::Waits(Say::WaitingInOrca));
                }
                if blocked && !waits {
                    tell(Early::Began);
                }
                blocked = waits;
            }
            _ => bail!("Orca lost track of the message ({}). What the agent answered is written there", wait["reason"].as_str().unwrap_or("unknown")),
        }
    }
    let read = run(&["read".into(), id, "--limit=50".into()]).await?;
    answer(&read, text).context("the agent ended without an answer in words")
}

/// The agents open in Orca on this computer.
pub async fn list() -> Result<Value> {
    run(["list".to_owned()].iter()).await
}

/// The last thing the agent said after this message.
fn answer(read: &Value, text: &str) -> Option<String> {
    let entries = read["entries"].as_array()?;
    let is = |entry: &Value, role: &str| entry["kind"] == "message" && entry["role"] == role;
    let asked = entries.iter().rposition(|entry| is(entry, "user") && entry["text"].as_str().is_some_and(|said| said.contains(text.trim())));
    let after = &entries[asked.map_or(0, |at| at + 1)..];
    // The next message may already be having its answer.
    let mine = after.iter().position(|entry| is(entry, "user")).map_or(after, |next| &after[..next]);
    let said = mine.iter().rfind(|entry| is(entry, "assistant") && entry["text"].as_str().is_some_and(|text| !text.trim().is_empty()))?;
    said["text"].as_str().map(str::to_owned)
}

async fn run(args: impl Iterator<Item = &String>) -> Result<Value> {
    let program = std::env::var_os("CLARIM_ORCA").map_or_else(|| find("orca"), Into::into);
    let output = Command::from(app(program))
        .arg("agent")
        .args(args)
        .arg("--json")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|_| Say::ProgramMissing)?;
    let reply: Value = serde_json::from_slice(&output.stdout).context("Orca did not answer. Is it open?")?;
    if reply["ok"] != true {
        if reply["error"]["code"] == "runtime_unavailable" {
            bail!(Say::OrcaClosed);
        }
        bail!("Orca: {}", reply["error"]["message"].as_str().unwrap_or("it refused, without a reason"));
    }
    Ok(reply["result"].clone())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    /// Stands in for Orca: gives the replies of a list, one per call, and writes down how it was called.
    fn stand_in(replies: &[Value]) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("clarim-orca-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        for (index, reply) in replies.iter().enumerate() {
            std::fs::write(folder.join(index.to_string()), reply.to_string()).unwrap();
        }
        let script =
            "#!/bin/sh\ncd \"$(dirname \"$0\")\"\nn=$(cat count 2>/dev/null || echo 0)\necho $((n+1)) > count\nprintf '%s\\n' \"$@\" >> calls\ncat \"$n\"\n";
        std::fs::write(folder.join("orca"), script).unwrap();
        std::fs::set_permissions(folder.join("orca"), std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: the only test that reads or writes it.
        unsafe { std::env::set_var("CLARIM_ORCA", folder.join("orca")) };
        folder
    }

    fn ok(result: Value) -> Value {
        json!({"ok": true, "result": result})
    }

    #[tokio::test]
    async fn a_message_goes_waits_and_is_answered() {
        let sent = ok(json!({"status": "accepted", "receipt": {"requestId": "r1", "delivery": "admitted_queued"}}));
        let wait = |more: Value| {
            let mut wait = json!({"requestId": "r1", "status": "timed_out"});
            wait.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            ok(wait)
        };
        let message = |role: &str, text: &str| json!({"kind": "message", "role": role, "text": text});
        let text = "--now \"rm\" $(touch x); e a segunda linha\nfim";
        let folder = stand_in(&[
            sent,
            wait(json!({"stage": "queued"})),
            wait(json!({"stage": "turn_running"})),
            wait(json!({"stage": "turn_running", "blockedOn": "permission"})),
            wait(json!({"stage": "turn_running", "blockedOn": "permission"})),
            wait(json!({"status": "done", "turn": "own", "outcome": "success"})),
            ok(
                json!({"entries": [message("assistant", "older"), message("user", text), message("assistant", "I will look"), {"kind": "tool", "name": "Bash"}, message("assistant", "Done."), message("assistant", "")]}),
            ),
            json!({"ok": false, "error": {"code": "agent_terminal_unsupported", "message": "terminal agents are refused"}}),
        ]);
        let (early, mut heard) = tokio::sync::mpsc::unbounded_channel();
        assert_eq!(ask("orca_session_id:1", Some("office"), text, Some(early)).await.unwrap(), "Done.");
        let mut all = Vec::new();
        while let Some(what) = heard.recv().await {
            all.push(what);
        }
        assert_eq!(all, [Early::Queued, Early::Began, Early::Waits(Say::WaitingInOrca)]);
        let calls = std::fs::read_to_string(folder.join("calls")).unwrap();
        assert!(calls.starts_with(&format!("agent\nsend\n--id=orca_session_id:1\n--text={text}\n--environment=office\n--json\n")), "{calls}");
        assert!(!folder.join("x").exists(), "the words of a person are never run");
        let refused = ask("orca_session_id:1", None, "hi", None).await.unwrap_err();
        assert_eq!(refused.to_string(), "Orca: terminal agents are refused");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_answer_of_the_next_message_is_not_ours() {
        let message = |role: &str, text: &str| json!({"kind": "message", "role": role, "text": text});
        let read = json!({"entries": [message("user", "one"), message("assistant", "First."), message("user", "two"), message("assistant", "Second.")]});
        assert_eq!(answer(&read, "one").as_deref(), Some("First."));
        assert_eq!(answer(&read, "two").as_deref(), Some("Second."));
    }
}
