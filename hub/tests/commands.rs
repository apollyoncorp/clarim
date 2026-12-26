//! What someone new types, right and wrong.
use std::process::Command;

struct Home(std::path::PathBuf);

impl Home {
    /// Whether it worked, and what it said.
    fn run(&self, args: &[&str]) -> (bool, String) {
        let done = Command::new(env!("CARGO_BIN_EXE_clarim-hub")).args(args).env("CLARIM_HOME", &self.0).output().unwrap();
        (done.status.success(), String::from_utf8_lossy(&[done.stdout, done.stderr].concat()).into_owned())
    }
}

#[test]
fn every_mistake_says_what_to_do() {
    let home = Home(std::env::temp_dir().join(format!("clarim-commands-{}", std::process::id())));
    let right = |args: &[&str], says: &str| {
        let (worked, said) = home.run(args);
        assert!(worked && said.contains(says), "{args:?}: {said}");
    };
    let wrong = |args: &[&str], says: &str| {
        let (worked, said) = home.run(args);
        assert!(!worked && said.contains(says), "{args:?}: {said}");
    };
    for help in [&[][..], &["help"], &["--help"], &["-h"]] {
        right(help, "clarim-hub add <name>");
    }
    right(&["--version"], env!("CARGO_PKG_VERSION"));
    wrong(&["nothing"], "clarim-hub --help");
    wrong(&["add", "Ada"], "clarim-hub --help");
    wrong(&["add", "Ada", "chrome", "1"], "claude, codex, muse and orca");
    wrong(&["add", "Ada", "codex", "1", "local-Z9"], "local-M1 to local-M5");
    right(&["add", "Ada", "codex", "1", "local-F4"], "Ada is on the list as ada");
    wrong(&["add", "ada", "codex", "2"], "already");
    right(&["add", "Ângela", "codex", "2"], "Ângela is on the list");
    wrong(&["send", "Ada", "hi"], "Clarim is closed");
    wrong(&["say", "Bia", "hi"], "there is no agent called Bia");
    wrong(&["remove", "Bia"], "there is no agent called Bia");
    right(&["remove", "ÂNGELA"], "");
    right(&["remove", "Ada"], "");
    wrong(&["remove", "Ada"], "there is no agent called Ada");
    std::fs::remove_dir_all(&home.0).unwrap();
}
