//! The chats that are open on this computer, for the person to choose which one an agent lives in.
use crate::agents::{self, App};
use crate::hub::Hub;
use crate::rpc::{app, find};
use crate::{codex, orca};
use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Chat {
    pub app: App,
    pub session: String,
    pub host: Option<String>,
    pub name: String,
    /// The folder or project it is about.
    pub place: String,
    /// It can receive a message now. A Claude chat needs the mod; a chat in Orca needs to be a chat, not a terminal.
    pub ready: bool,
}

/// An app that is not installed, is closed or takes too long has no chats.
pub async fn open(hub: &Hub) -> Vec<Chat> {
    let quick = async |chats: std::pin::Pin<Box<dyn Future<Output = Result<Vec<Chat>>> + Send>>| {
        tokio::time::timeout(Duration::from_secs(8), chats).await.ok().and_then(Result::ok).unwrap_or_default()
    };
    let (codex, muse, orca) = tokio::join!(
        quick(Box::pin(async { Ok(in_codex(&codex::list().await?)) })),
        quick(Box::pin(async { Ok(in_muse(&run("muse", &["sessions", "--json"]).await?)) })),
        quick(Box::pin(async { Ok(in_orca(&orca::list().await?)) })),
    );
    let mut all = in_claude(hub);
    all.extend(codex.into_iter().chain(muse).chain(orca));
    // Those that work now come first; the rest keeps its order.
    all.sort_by_key(|chat| !chat.ready);
    all
}

async fn run(program: &str, args: &[&str]) -> Result<Value> {
    let output = tokio::process::Command::from(app(find(program))).args(args).stdin(std::process::Stdio::null()).kill_on_drop(true).output().await?;
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn last(path: &Value) -> String {
    let path = path.as_str().unwrap_or_default();
    Path::new(path).file_name().map_or_else(|| path.to_owned(), |name| name.to_string_lossy().into_owned())
}

/// Claude Code leaves a note of each session that is running.
fn in_claude(hub: &Hub) -> Vec<Chat> {
    let notes = std::fs::read_dir(agents::claude_home().join("sessions")).into_iter().flatten().flatten();
    let mut chats: Vec<(i64, Chat)> = notes
        .filter_map(|file| {
            let note: Value = serde_json::from_slice(&std::fs::read(file.path()).ok()?).ok()?;
            let session = note["sessionId"].as_str()?.to_owned();
            let ready = hub.listening(&session);
            let chat = Chat { app: App::Claude, session, host: None, name: text(&note["name"]), place: last(&note["cwd"]), ready };
            Some((note["updatedAt"].as_i64().unwrap_or_default(), chat))
        })
        .collect();
    // With another settings folder in the terminal, the notes are where Clarim does not look.
    for (session, cwd) in hub.listeners() {
        if !chats.iter().any(|(_, chat)| chat.session == session) {
            chats.push((0, Chat { app: App::Claude, name: session.chars().take(8).collect(), session, host: None, place: last(&cwd.into()), ready: true }));
        }
    }
    chats.sort_by_key(|(when, _)| std::cmp::Reverse(*when));
    chats.into_iter().map(|(_, chat)| chat).collect()
}

fn in_codex(threads: &Value) -> Vec<Chat> {
    let chat = |thread: &Value| {
        let name = [&thread["name"], &thread["preview"]].into_iter().map(text).find(|name| !name.is_empty()).unwrap_or_default();
        Some(Chat { app: App::Codex, session: thread["id"].as_str()?.into(), host: None, name, place: last(&thread["cwd"]), ready: true })
    };
    threads["data"].as_array().into_iter().flatten().filter(|thread| thread["parentThreadId"].is_null()).filter_map(chat).collect()
}

fn in_muse(sessions: &Value) -> Vec<Chat> {
    let chat = |chat: &Value| {
        let ready = chat["attachable"] == true;
        Some(Chat {
            app: App::Muse,
            session: chat["sessionId"].as_str()?.into(),
            host: None,
            name: text(&chat["name"]),
            place: text(&chat["workspaceLabel"]),
            ready,
        })
    };
    sessions["sessions"].as_array().into_iter().flatten().filter_map(chat).collect()
}

fn in_orca(agents: &Value) -> Vec<Chat> {
    let chat = |agent: &Value| {
        let session = format!("orca_session_id:{}", agent["orcaSessionId"].as_str()?.trim_start_matches("orca_session_id:"));
        let name = [&agent["title"], &agent["agent"]].into_iter().map(text).find(|name| !name.is_empty()).unwrap_or_default();
        Some(Chat { app: App::Orca, session, host: None, name, place: text(&agent["workspace"]), ready: agent["kind"] == "chat" })
    };
    agents["agents"].as_array().into_iter().flatten().filter_map(chat).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_app_says_it_in_its_own_way() {
        let codex = in_codex(&json!({"data": [
            {"id": "1", "name": null, "preview": "fix\n the  bug", "cwd": "/a/shop", "parentThreadId": null},
            {"id": "2", "name": "child", "cwd": "/a", "parentThreadId": "1"},
        ]}));
        assert_eq!(codex.iter().map(|c| (c.name.as_str(), c.place.as_str(), c.ready)).collect::<Vec<_>>(), [("fix the bug", "shop", true)]);
        let muse = in_muse(&json!({"sessions": [{"sessionId": "3", "name": "docs", "workspaceLabel": "site", "attachable": false}]}));
        assert_eq!((muse[0].session.as_str(), muse[0].ready), ("3", false));
        let orca = in_orca(&json!({"agents": [{"orcaSessionId": "4", "kind": "terminal", "agent": "claude", "title": "", "workspace": "w"}]}));
        assert_eq!((orca[0].session.as_str(), orca[0].name.as_str(), orca[0].ready), ("orca_session_id:4", "claude", false));
        assert_eq!(in_codex(&json!(null)), []);
    }
}
