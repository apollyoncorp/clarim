//! The list of agents, changed by many at once.
use clarim_hub::agents;
use serde_json::json;

#[test]
fn many_changes_at_once_lose_no_agent() {
    let home = std::env::temp_dir().join(format!("clarim-many-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: the only test of this program, before it starts anything.
    unsafe { std::env::set_var("CLARIM_HOME", &home) };
    std::thread::scope(|scope| {
        for n in 0..24 {
            scope.spawn(move || {
                let agent = json!({"id": "", "name": format!("Agent {n}"), "app": "claude", "session": format!("s{n}"), "voice": {"name": ""}});
                agents::keep(serde_json::from_value(agent).unwrap()).unwrap();
            });
        }
    });
    let list = agents::load().unwrap();
    assert_eq!(list.len(), 24);
    let ids: std::collections::HashSet<_> = list.iter().map(|agent| &agent.id).collect();
    assert_eq!(ids.len(), 24);
    mistakes_by_hand(&home.join("agents.json"));
    std::fs::remove_dir_all(home).unwrap();
}

/// The file is changed by hand while Clarim is open.
fn mistakes_by_hand(file: &std::path::Path) {
    let agent = |id: &str| json!({"id": id, "name": id, "app": "claude", "session": id, "voice": {"name": "local-F1"}});
    let there = || agents::load().map(|list| list.into_iter().map(|agent| agent.id).collect::<Vec<_>>().join(" ")).unwrap_or_else(|error| format!("{error:#}"));
    let new = || agents::keep(serde_json::from_value(json!({"id": "", "name": "New", "app": "codex", "session": "n", "voice": {"name": ""}})).unwrap());

    std::fs::write(file, format!("\u{feff}{}", json!([agent("ana"), agent("rui")]))).unwrap();
    assert_eq!(there(), "ana rui");
    // A comma too many, half of the file, nothing at all: everyone stays, and no command writes over it.
    for broken in ["[{\"id\": \"ana\",}]", "[{\"id\"", ""] {
        std::fs::write(file, broken).unwrap();
        assert_eq!(there(), "ana rui", "{broken}");
        assert!(new().is_err() && agents::remove("ana").is_err());
        assert_eq!(std::fs::read_to_string(file).unwrap(), broken);
    }
    // One with a mistake, and one twice.
    let mut wrong = agent("bia");
    wrong["app"] = "gemini".into();
    std::fs::write(file, json!([agent("ana"), wrong, agent("rui"), agent("ana")]).to_string()).unwrap();
    assert_eq!(there(), "ana rui");
    assert!(new().is_err());
    std::fs::write(file, json!([agent("rui")]).to_string()).unwrap();
    assert_eq!(there(), "rui");
    assert!(new().is_ok());
    let log = std::fs::read_to_string(file.with_file_name("clarim.log")).unwrap();
    assert!(log.contains("agent 2: unknown variant `gemini`") && log.contains("agent 4: another one has the id ana"), "{log}");
    assert_eq!(log.lines().count(), 4, "{log}");
}
