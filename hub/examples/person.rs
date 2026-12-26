//! The person, for tests with real chats and no sound. Each line that comes in is what was said,
//! `{"id": 1, "to": "ada", "text": "..."}`, and each line that goes out is something that happened.
use clarim_hub::hub::{By, Hub};
use serde_json::{Value, json};
use tokio::io::AsyncBufReadExt;
use tokio::sync::mpsc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let hub = Hub::default();
    tokio::spawn(hub.clone().serve());
    let mut events = hub.events();
    tokio::spawn(async move {
        while let Ok(event) = events.recv().await {
            println!("{event}");
        }
    });
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let said: Value = serde_json::from_str(&line)?;
        let hub = hub.clone();
        tokio::spawn(async move {
            let (early, mut told) = mpsc::unbounded_channel();
            let id = said["id"].clone();
            tokio::spawn(async move {
                while let Some(early) = told.recv().await {
                    println!("{}", json!({"id": id, "early": format!("{early:?}")}));
                }
            });
            let answer = hub.send_and_hear(By::Person, said["to"].as_str().unwrap_or_default(), said["text"].as_str().unwrap_or_default(), Some(early)).await;
            println!(
                "{}",
                match answer {
                    Ok(answer) => json!({"id": said["id"], "answer": answer}),
                    Err(error) => json!({"id": said["id"], "error": error.to_string()}),
                }
            );
        });
    }
    hub.close();
    Ok(())
}
