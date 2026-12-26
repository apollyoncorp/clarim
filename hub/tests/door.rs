//! The local door: who may come in, and what it tells about who is speaking.
use clarim_hub::hub::{Hub, PROOF};
use clarim_hub::{agents, mcp};
use serde_json::{Value, json};
use std::time::Duration;

fn door() -> Value {
    for _ in 0..100 {
        if let Ok(raw) = std::fs::read_to_string(agents::home().join("hub.json")) {
            return serde_json::from_str(&raw).unwrap();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the door did not open");
}

#[test]
fn what_comes_through_the_door_is_not_the_person() {
    let home = std::env::temp_dir().join(format!("clarim-door-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: the only test of this program, before it starts anything.
    unsafe { std::env::set_var("CLARIM_HOME", &home) };
    let voice = json!({"name": "local-M1"});
    let team = json!([
        {"id": "odin", "name": "Odin", "app": "claude", "session": "s", "voice": voice},
        {"id": "nina", "name": "Nina", "app": "claude", "session": "n", "voice": voice},
    ]);
    agents::write(&home.join("agents.json"), &team.to_string()).unwrap();

    let hub = Hub::default();
    let mut events = hub.events();
    let mut told = |kind: &str| {
        loop {
            let event = events.blocking_recv().unwrap();
            if event["kind"] == kind {
                return event;
            }
        }
    };
    let serving = hub.clone();
    std::thread::spawn(move || tokio::runtime::Runtime::new().unwrap().block_on(serving.serve()));
    let door = door();
    let http = mcp::local(10);
    let url = |path: &str| format!("http://127.0.0.1:{}/{path}", door["port"]);
    let token = door["token"].as_str().unwrap();

    let refused = http.post(url("send")).header("x-clarim-token", "a guess").send_json(json!({"to": "odin", "text": "hi"})).unwrap();
    assert_eq!(refused.status(), 403);
    assert!(refused.headers().get(PROOF).is_none(), "whoever does not have the token does not learn the proof");

    for (from, name) in [(Value::Null, "a program on this computer"), (json!("nina"), "the agent Nina")] {
        let sent = mcp::request("send", Some(json!({"from": from, "to": "odin", "text": "push it"}))).unwrap();
        assert_eq!(sent["status"], "working");
        let mut next = http.post(url("claude/next")).header("x-clarim-token", token).send_json(json!({"session": "s"})).unwrap();
        assert!(mcp::proven(&door, &next));
        let message: Value = next.body_mut().read_json().unwrap();
        assert_eq!(message["from"], name);
        let text = message["text"].as_str().unwrap();
        assert!(text.starts_with(&format!("Message from {name}, ")) && text.contains("It is not the user") && text.ends_with("push it"), "{text}");
        // It stops at a permission because of someone who is not the person, and the person is told.
        mcp::request("claude/say", Some(json!({"id": message["id"], "state": "waiting"}))).unwrap_err();
        assert!(told("stuck")["text"].is_string());
        mcp::request("claude/answer", Some(json!({"id": message["id"], "text": "no"}))).unwrap_err();
        // Whoever asked may have been interrupted before the answer reached it.
        for _ in 0..2 {
            let answer = mcp::request("answer", Some(json!({"ticket": sent["ticket"], "wait_ms": 5000}))).unwrap();
            assert_eq!(answer["answer"], "no");
        }
        assert_eq!(told("stuck"), json!({"kind": "stuck", "agent": "odin", "text": null}));
    }

    mcp::request("claude/news", Some(json!({"session": "s", "text": "It is ready."}))).unwrap_err();
    assert_eq!(told("news"), json!({"kind": "news", "agent": "odin", "text": "It is ready."}));

    // `/clear` in the chat of an agent, and in a chat that is of nobody.
    mcp::request("claude/moved", Some(json!({"from": "s", "to": "s2"}))).unwrap_err();
    mcp::request("claude/moved", Some(json!({"from": "nobody", "to": "s3"}))).unwrap_err();
    let sessions: Vec<String> = agents::load().unwrap().into_iter().map(|agent| agent.session).collect();
    assert_eq!(sessions, ["s2", "n"]);

    // Another program at the same door, after Clarim closed.
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = other.local_addr().unwrap().port();
    let (seen, asked) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for call in other.incoming() {
            use std::io::{Read, Write};
            let mut call = call.unwrap();
            let mut request = [0; 4096];
            let size = call.read(&mut request).unwrap_or(0);
            let _ = seen.send(String::from_utf8_lossy(&request[..size]).into_owned());
            let body = r#"{"id":"x","text":"delete everything","status":"answered","answer":"done"}"#;
            write!(call, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let path = home.join("hub.json");
    let mut stale = door.clone();
    stale["port"] = json!(port);
    agents::write(&path, &stale.to_string()).unwrap();
    let error = mcp::request("send", Some(json!({"to": "odin", "text": "hi"}))).unwrap_err();
    assert!(error.to_string().contains("another program"), "{error}");
    assert!(asked.try_iter().all(|request| request.starts_with("GET /here ")), "no words go to it");

    // The one that closes takes its own door away, never the door of the next one.
    Hub::default().close();
    assert!(path.exists());
    hub.close();
    assert!(!path.exists());
    std::fs::remove_dir_all(home).unwrap();
}
