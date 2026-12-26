//! Codex: resume the thread on an app-server and start a turn in it. The server that Codex keeps running
//! comes first, so an open Codex screen shows the message arrive; without one, a server of our own does it.
use crate::hub::Early;
use crate::lang::Say;
use crate::line::{Line, Told, Turn};
use crate::rpc::Rpc;
use anyhow::{Error, Result, anyhow, bail};
use serde_json::{Value, json};
#[cfg(unix)]
use std::time::Duration;

pub async fn ask(line: &Line, by_person: bool, thread: &str, text: &str, early: Told) -> Result<String> {
    let begin = async |turn: &mut Turn| {
        let (rpc, ours) = match shared(thread).await {
            Some(rpc) => (rpc, false),
            None => {
                let mut rpc = Rpc::spawn("codex", &["app-server"])?;
                // Until it has closed, another one cannot take this conversation.
                rpc.keeps = turn.door.take();
                (resume(rpc, thread).await?, true)
            }
        };
        talk(rpc, ours, thread, text, turn).await
    };
    line.ask(by_person, Some(text), early, begin).await
}

async fn talk(mut rpc: Rpc, ours: bool, thread: &str, text: &str, now: &mut Turn) -> Result<String> {
    let started = rpc.call("turn/start", json!({"threadId": thread, "input": [{"type": "text", "text": text}]})).await?;
    let turn = started["turn"]["id"].clone();
    let mut answer = String::new();
    loop {
        let event = tokio::select! {
            event = rpc.event() => event?,
            more = now.more() => {
                let input = json!([{"type": "text", "text": more.text}]);
                // Refused when the turn has just ended.
                if rpc.call("turn/steer", json!({"threadId": thread, "input": input, "expectedTurnId": turn})).await.is_ok() {
                    now.enters(more);
                }
                continue;
            }
        };
        let params = &event["params"];
        if let Some(no) = refusal(event["method"].as_str().unwrap_or_default()) {
            // Clarim never approves. On our own server nobody else could answer, and the turn would wait forever: the
            // agent hears a no, and says what it could not do. On the shared one, the person answers in the chat.
            if ours {
                rpc.reply(&event["id"], no).await?;
            } else if params["threadId"].as_str().is_none_or(|of| of == thread) {
                now.tell(Early::Waits(Say::WaitingInChat));
            }
            continue;
        }
        match event["method"].as_str() {
            Some("item/completed") if params["item"]["type"] == "agentMessage" && params["turnId"] == turn => {
                answer = params["item"]["text"].as_str().unwrap_or_default().to_owned();
                if params["item"]["phase"] == "commentary" {
                    now.works(&answer);
                }
            }
            // Not every model tells the phase. What comes before a command or a search is not the answer.
            Some("item/started") if params["turnId"] == turn => {
                if !matches!(params["item"]["type"].as_str(), None | Some("agentMessage" | "reasoning" | "userMessage" | "hookPrompt")) {
                    now.works(&answer);
                }
            }
            Some("serverRequest/resolved") if params["threadId"] == thread => now.tell(Early::Began),
            Some("turn/completed") if params["turn"]["id"] == turn => {
                return match params["turn"]["status"].as_str() {
                    Some("failed") => Err(failure(&params["turn"]["error"])),
                    Some("interrupted") => bail!(Say::StoppedInChat),
                    _ => Ok(answer),
                };
            }
            _ => {}
        }
    }
}

/// Why a turn failed, in our words when they say it better than those of Codex.
fn failure(error: &Value) -> Error {
    let info = &error["codexErrorInfo"];
    // Some kinds are a name, others an object with the answer of the service.
    let (kind, status) = match info.as_object().and_then(|info| info.iter().next()) {
        Some((kind, detail)) => (kind.as_str(), detail["httpStatusCode"].as_u64()),
        None => (info.as_str().unwrap_or_default(), None),
    };
    let message = error["message"].as_str().unwrap_or("the turn failed");
    crate::log::write(&format!("codex: {message}"));
    match kind {
        _ if status == Some(401) => Say::AgentLogin.into(),
        "unauthorized" => Say::AgentLogin.into(),
        "usageLimitExceeded" | "sessionBudgetExceeded" => Say::AgentSpent.into(),
        _ if kind.ends_with("SpendLimitExceeded") => Say::AgentSpent.into(),
        "contextWindowExceeded" => Say::AgentFull.into(),
        "rateLimitExceeded" | "serverOverloaded" | "internalServerError" | "flexUnavailable" | "policyCapacityUnavailable" => Say::AgentDown.into(),
        "httpConnectionFailed" | "responseStreamConnectionFailed" | "responseStreamDisconnected" | "responseTooManyFailedAttempts" => Say::AgentDown.into(),
        // What it says when the connection drops in the middle has no kind of its own.
        "other" if message.starts_with("stream disconnected") => Say::AgentDown.into(),
        _ => anyhow!("Codex: {message}"),
    }
}

/// How to say no to each thing Codex can ask the person.
fn refusal(method: &str) -> Option<Value> {
    Some(match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => json!({"decision": "decline"}),
        "execCommandApproval" | "applyPatchApproval" => json!({"decision": "denied"}),
        "item/permissions/requestApproval" => json!({"permissions": {}}),
        "item/tool/requestUserInput" => json!({"answers": {}}),
        "mcpServer/elicitation/request" => json!({"action": "decline"}),
        _ => return None,
    })
}

/// The latest conversations.
pub async fn list() -> Result<Value> {
    let mut rpc = begin(Rpc::spawn("codex", &["app-server"])?).await?;
    rpc.call("thread/list", json!({"limit": 20, "sortKey": "updated_at"})).await
}

async fn begin(mut rpc: Rpc) -> Result<Rpc> {
    rpc.greet(json!({"clientInfo": {"name": "clarim", "title": "Clarim", "version": env!("CARGO_PKG_VERSION")}})).await?;
    Ok(rpc)
}

async fn resume(rpc: Rpc, thread: &str) -> Result<Rpc> {
    let mut rpc = begin(rpc).await?;
    match rpc.call("thread/resume", json!({"threadId": thread})).await {
        // Another Codex has it, and shares it with nobody.
        Err(error) if error.to_string().contains("active writer") => bail!(Say::ChatTaken),
        Err(error) if error.to_string().contains("no rollout found") => bail!(Say::ChatGone),
        resumed => resumed.map(|_| rpc),
    }
}

#[cfg(unix)]
async fn shared(thread: &str) -> Option<Rpc> {
    let path = std::env::var_os("CLARIM_CODEX_SOCKET").map(std::path::PathBuf::from).or_else(|| {
        let home = std::env::var_os("CODEX_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".codex")))?;
        Some(home.join("app-server-control/app-server-control.sock"))
    })?;
    join(&path, thread, Duration::from_secs(20)).await
}

/// A server that is stuck takes the call and says nothing. Then our own does the work.
#[cfg(unix)]
async fn join(path: &std::path::Path, thread: &str, patience: Duration) -> Option<Rpc> {
    let joined = async { resume(Rpc::socket(path).await?, thread).await };
    tokio::time::timeout(patience, joined).await.ok()?.ok()
}

#[cfg(not(unix))]
async fn shared(_thread: &str) -> Option<Rpc> {
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    fn alone() -> Turn {
        Turn::new(None, tokio::sync::mpsc::unbounded_channel().1)
    }

    /// A Codex without a computer: it asks for a permission in the middle, and somebody else gives it.
    #[tokio::test]
    async fn a_permission_is_told_and_never_given() {
        let path = std::env::temp_dir().join(format!("clarim-{}.sock", std::process::id()));
        let door = tokio::net::UnixListener::bind(&path).unwrap();
        // SAFETY: no other test reads this variable.
        unsafe { std::env::set_var("CLARIM_CODEX_SOCKET", &path) };
        let codex = tokio::spawn(async move {
            let mut socket = tokio_tungstenite::accept_async(door.accept().await.unwrap().0).await.unwrap();
            let mut heard = Vec::new();
            while let Some(Ok(message)) = socket.next().await {
                let Ok(asked) = serde_json::from_str::<Value>(message.to_text().unwrap_or_default()) else { break };
                heard.push(asked["method"].as_str().unwrap_or("a reply").to_owned());
                let mut say = vec![];
                if !asked["id"].is_null() {
                    say.push(json!({"id": asked["id"], "result": {"turn": {"id": "t"}}}));
                }
                if asked["method"] == "turn/start" {
                    say.push(json!({"id": 7, "method": "item/commandExecution/requestApproval", "params": {"threadId": "other", "turnId": "x"}}));
                    say.push(json!({"id": 8, "method": "item/commandExecution/requestApproval", "params": {"threadId": "thread", "turnId": "t"}}));
                    say.push(json!({"method": "serverRequest/resolved", "params": {"threadId": "thread", "requestId": 8}}));
                    say.push(json!({"method": "item/completed", "params": {"turnId": "t", "item": {"type": "agentMessage", "text": "Done."}}}));
                    say.push(json!({"method": "turn/completed", "params": {"turn": {"id": "t", "status": "completed"}}}));
                }
                for line in say {
                    if socket.send(Message::text(line.to_string())).await.is_err() {
                        return heard;
                    }
                }
            }
            heard
        });
        let (early, mut told) = tokio::sync::mpsc::unbounded_channel();
        assert_eq!(ask(&Line::default(), true, "thread", "hi", Some(early)).await.unwrap(), "Done.");
        assert_eq!((told.recv().await, told.recv().await, told.recv().await), (Some(Early::Waits(Say::WaitingInChat)), Some(Early::Began), None));
        assert_eq!(codex.await.unwrap(), ["initialize", "initialized", "thread/resume", "turn/start"]);
        std::fs::remove_file(path).unwrap();
    }

    /// Nobody else could answer on a server that only Clarim uses: it says no, and the turn goes on.
    #[tokio::test]
    async fn alone_with_codex_every_permission_is_refused() {
        let ask = |id: u64, method: &str| json!({"id": id, "method": method, "params": {"threadId": "thread", "turnId": "t"}});
        let (rpc, heard) = crate::rpc::pretend(
            "codex",
            json!({"turn": {"id": "t"}}),
            "turn/start",
            vec![
                ask(1, "item/commandExecution/requestApproval"),
                ask(2, "item/permissions/requestApproval"),
                json!({"method": "item/completed", "params": {"turnId": "t", "item": {"type": "agentMessage", "text": "I could not."}}}),
                json!({"method": "turn/completed", "params": {"turn": {"id": "t", "status": "completed"}}}),
            ],
        )
        .await;
        assert_eq!(talk(rpc, true, "thread", "hi", &mut alone()).await.unwrap(), "I could not.");
        let replies: Vec<Value> = heard.await.unwrap().into_iter().filter(|said| said["method"].is_null()).map(|said| said["result"].clone()).collect();
        assert_eq!(replies, [json!({"decision": "decline"}), json!({"permissions": {}})]);
    }

    /// Esc in the chat of Codex. What it had said until then is not the answer.
    #[tokio::test]
    async fn a_turn_that_was_stopped_is_told() {
        let events = vec![
            json!({"method": "item/completed", "params": {"turnId": "t", "item": {"type": "agentMessage", "text": "I will look"}}}),
            json!({"method": "turn/completed", "params": {"turn": {"id": "t", "status": "interrupted"}}}),
        ];
        let (rpc, _heard) = crate::rpc::pretend("codex-stopped", json!({"turn": {"id": "t"}}), "turn/start", events).await;
        assert_eq!(talk(rpc, true, "thread", "hi", &mut alone()).await.unwrap_err().downcast_ref(), Some(&Say::StoppedInChat));
    }

    /// What the person says meanwhile enters the turn, and the answer is only told once.
    #[tokio::test]
    async fn said_in_the_middle_it_enters_the_turn() {
        let story = vec![
            json!({"method": "item/completed", "params": {"turnId": "t", "item": {"type": "agentMessage", "text": "Pineapple."}}}),
            json!({"method": "turn/completed", "params": {"turn": {"id": "t", "status": "completed"}}}),
        ];
        let (rpc, heard) = crate::rpc::pretend("codex-more", json!({"turn": {"id": "t"}}), "turn/steer", story).await;
        let line = Line::default();
        let (early, mut told) = tokio::sync::mpsc::unbounded_channel();
        let first = line.ask(true, Some("banana"), None, async move |turn: &mut Turn| talk(rpc, true, "thread", "banana", turn).await);
        let second = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            line.ask(true, Some("pineapple instead"), Some(early), async |_| unreachable!("it has a turn already")).await
        };
        let (first, second) = tokio::join!(first, second);
        assert_eq!((first.unwrap().as_str(), second.unwrap().as_str(), told.recv().await), ("", "Pineapple.", Some(Early::Began)));
        let steer = heard.await.unwrap().into_iter().find(|said| said["method"] == "turn/steer").unwrap();
        assert_eq!((&steer["params"]["expectedTurnId"], &steer["params"]["input"][0]["text"]), (&json!("t"), &json!("pineapple instead")));
    }

    /// The person hears that it went to work, once, whether or not the model tells the phase.
    #[tokio::test]
    async fn what_it_says_before_the_work_is_heard_at_once() {
        for phase in [json!("commentary"), Value::Null] {
            let says = |text: &str, phase: &Value| json!({"method": "item/completed", "params": {"turnId": "t", "item": {"type": "agentMessage", "text": text, "phase": phase}}});
            let works = json!({"method": "item/started", "params": {"turnId": "t", "item": {"type": "commandExecution"}}});
            let ends = json!({"method": "turn/completed", "params": {"turn": {"id": "t", "status": "completed"}}});
            let story =
                vec![says("I will look.", &phase), works.clone(), says("Almost there.", &phase), works, says("Found it.", &json!("final_answer")), ends];
            let (rpc, _heard) = crate::rpc::pretend("codex-works", json!({"turn": {"id": "t"}}), "turn/start", story).await;
            let (early, mut told) = tokio::sync::mpsc::unbounded_channel();
            let mut turn = Turn::new(Some(early), tokio::sync::mpsc::unbounded_channel().1);
            assert_eq!(talk(rpc, true, "thread", "hi", &mut turn).await.unwrap(), "Found it.");
            drop(turn);
            assert_eq!((told.recv().await, told.recv().await), (Some(Early::Said("I will look.".into())), None));
        }
    }

    #[test]
    fn a_failure_is_told_in_words_of_ours() {
        for (info, say) in [
            (json!("usageLimitExceeded"), Some(Say::AgentSpent)),
            (json!("projectSpendLimitExceeded"), Some(Say::AgentSpent)),
            (json!({"httpConnectionFailed": {"httpStatusCode": 401}}), Some(Say::AgentLogin)),
            (json!({"httpConnectionFailed": {"httpStatusCode": 503}}), Some(Say::AgentDown)),
            (json!("contextWindowExceeded"), Some(Say::AgentFull)),
            (json!("other"), None),
            (Value::Null, None),
        ] {
            assert_eq!(failure(&json!({"message": "It failed", "codexErrorInfo": info})).downcast_ref(), say.as_ref());
        }
        assert_eq!(failure(&json!({"message": "It failed"})).to_string(), "Codex: It failed");
    }

    #[tokio::test]
    async fn a_stuck_server_is_left_behind() {
        let path = std::env::temp_dir().join(format!("clarim-stuck-{}.sock", std::process::id()));
        let _door = tokio::net::UnixListener::bind(&path).unwrap();
        assert!(join(&path, "thread", Duration::from_millis(200)).await.is_none());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn no_way_of_refusing_is_a_yes() {
        for method in ["item/commandExecution/requestApproval", "item/fileChange/requestApproval", "execCommandApproval", "applyPatchApproval"] {
            assert!(["decline", "denied"].contains(&refusal(method).unwrap()["decision"].as_str().unwrap()));
        }
        assert_eq!(refusal("item/permissions/requestApproval").unwrap(), json!({"permissions": {}}));
        assert!(refusal("item/completed").is_none());
    }
}
