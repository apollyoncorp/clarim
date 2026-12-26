//! Muse Code: attach to the open session and start a turn in it.
use crate::hub::Early;
use crate::lang::Say;
use crate::line::{Line, Told, Turn};
use crate::rpc::Rpc;
use anyhow::{Error, Result, anyhow, bail};
use serde_json::{Value, json};
use uuid::Uuid;

pub async fn ask(line: &Line, by_person: bool, session: &str, text: &str, early: Told) -> Result<String> {
    let begin = async |turn: &mut Turn| talk(Rpc::spawn("muse", &["attach", "--stdio", session])?, session, text, turn).await;
    // It has a way to enter the running turn, but near the end of one it takes the words and drops them (1.5.5).
    line.ask(by_person, None, early, begin).await
}

async fn talk(mut rpc: Rpc, session: &str, text: &str, now: &mut Turn) -> Result<String> {
    rpc.greet(json!({"clientInfo": {"name": "clarim", "version": env!("CARGO_PKG_VERSION")}})).await?;
    match rpc.call("session/resume", json!({"commandId": Uuid::now_v7(), "sessionId": session, "excludeItems": true})).await {
        // Another Muse has it, and shares it with nobody.
        Err(error) if error.to_string().contains("already in use") => bail!(Say::ChatTaken),
        Err(error) if error.to_string().ends_with("not found") => bail!(Say::ChatGone),
        resumed => resumed?,
    };
    let started = rpc.call("turn/start", json!({"commandId": Uuid::now_v7(), "sessionId": session, "input": [{"type": "text", "text": text}]})).await?;
    let turn = started["turnId"].clone();
    let queued = started["disposition"] == "queued";
    if queued {
        now.tell(Early::Queued);
    }
    let mut answer = String::new();
    // Items carry no turn id, so only those between our turn's start and its end count.
    let mut running = false;
    let mut blocked = false;
    loop {
        let event = rpc.event().await?;
        let params = &event["params"];
        match event["method"].as_str() {
            Some("turn/started") => {
                running = params["turnId"] == turn;
                if running && queued {
                    now.tell(Early::Began);
                }
            }
            // The person took it back before it began.
            Some("turn/unqueued" | "turn/retracted") if params["turnId"] == turn && params["outcome"].as_str().is_none_or(|how| how == "accepted") => {
                bail!(Say::StoppedInChat)
            }
            Some("item/completed") if running && params["item"]["kind"] == "agentMessage" => {
                answer = params["item"]["text"].as_str().unwrap_or_default().to_owned();
                if params["item"]["messagePhase"] == "commentary" {
                    now.works(&answer);
                }
            }
            // What comes before a command or a search is not the answer.
            Some("item/started") if running && matches!(params["item"]["kind"].as_str(), Some("toolCall" | "subagent" | "workflow" | "webSearch")) => {
                now.works(&answer);
            }
            // Clarim never answers these: the person does, in the chat.
            Some("approval/request" | "approval/requested" | "userInput/request" | "userInput/requested") if running && !blocked => {
                blocked = true;
                if !event["id"].is_null() {
                    // "It is on a screen", and nothing else. The answer itself goes by another way.
                    rpc.reply(&event["id"], json!({})).await?;
                }
                now.tell(Early::Waits(Say::WaitingInChat));
            }
            Some("approval/resolved" | "userInput/settled") if blocked => {
                blocked = false;
                now.tell(Early::Began);
            }
            Some("turn/completed") if params["turnId"] == turn => {
                // Without a reason when the program that held the conversation died.
                if params["terminal"] == "failed" || !params["error"].is_null() {
                    return Err(failure(&params["error"]));
                }
                // What it had said until then is not the answer.
                if params["terminal"] == "cancelled" {
                    bail!(Say::StoppedInChat);
                }
                return Ok(answer);
            }
            _ => {}
        }
    }
}

/// Why a turn failed, in our words when they say it better than those of Muse Code.
fn failure(error: &Value) -> Error {
    let message = error["message"].as_str().unwrap_or("the turn failed");
    crate::log::write(&format!("muse: {message}"));
    match error["kind"].as_str() {
        _ if !error["quota"].is_null() => Say::AgentSpent.into(),
        Some("authRequired") => Say::AgentLogin.into(),
        Some("contextOverflow") => Say::AgentFull.into(),
        Some("modelError") if error["retryable"] == true => Say::AgentDown.into(),
        _ => anyhow!("Muse Code: {message}"),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::rpc::pretend;

    #[test]
    fn a_failure_is_told_in_words_of_ours() {
        for (error, say) in [
            (json!({"kind": "modelError", "retryable": false, "quota": {"limitKind": "tierLimit", "resetsAtMs": 1}}), Some(Say::AgentSpent)),
            (json!({"kind": "authRequired"}), Some(Say::AgentLogin)),
            (json!({"kind": "contextOverflow"}), Some(Say::AgentFull)),
            (json!({"kind": "modelError", "retryable": true}), Some(Say::AgentDown)),
            (json!({"kind": "stepLimit"}), None),
            (Value::Null, None),
        ] {
            assert_eq!(failure(&error).downcast_ref(), say.as_ref());
        }
        assert_eq!(failure(&json!({"kind": "stepLimit", "message": "Too many steps"})).to_string(), "Muse Code: Too many steps");
    }

    #[tokio::test]
    async fn a_permission_is_told_and_never_given() {
        let (rpc, heard) = pretend(
            "muse",
            json!({"turnId": "t"}),
            "turn/start",
            vec![
                json!({"id": 1, "method": "approval/request", "params": {"turnId": "another"}}),
                json!({"method": "turn/started", "params": {"turnId": "t"}}),
                json!({"method": "approval/requested", "params": {"turnId": "t"}}),
                json!({"id": 2, "method": "approval/request", "params": {"turnId": "t"}}),
                json!({"method": "approval/resolved", "params": {"turnId": "t"}}),
                json!({"id": 3, "method": "userInput/request", "params": {"turnId": "t"}}),
                json!({"method": "userInput/settled", "params": {"turnId": "t"}}),
                json!({"method": "item/completed", "params": {"item": {"kind": "agentMessage", "text": "Done."}}}),
                json!({"method": "turn/completed", "params": {"turnId": "t"}}),
            ],
        )
        .await;
        let (early, mut told) = tokio::sync::mpsc::unbounded_channel();
        assert_eq!(talk(rpc, "s", "hi", &mut Turn::new(Some(early), tokio::sync::mpsc::unbounded_channel().1)).await.unwrap(), "Done.");
        for expected in [Early::Waits(Say::WaitingInChat), Early::Began, Early::Waits(Say::WaitingInChat), Early::Began] {
            assert_eq!(told.recv().await, Some(expected));
        }
        assert_eq!(told.recv().await, None);
        // It says that it saw a question, and nothing that decides it.
        let heard = heard.await.unwrap();
        assert!(heard.iter().all(|said| said["method"].is_string() || said["result"] == json!({})), "{heard:?}");
        assert!(!heard.iter().any(|said| ["approval/decide", "userInput/answer"].contains(&said["method"].as_str().unwrap_or_default())));
    }
}
