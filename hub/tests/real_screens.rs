//! What Claude Code 2.1.354 drew in a terminal of 45 by 130, and what `typist` sees in it.
#![cfg(unix)]
use clarim_hub::typist::{Prompt, list_of_chats, prompt};

fn draw(name: &str, piece: usize) -> vt100::Parser {
    let mut view = vt100::Parser::new(45.try_into().unwrap(), 130.try_into().unwrap(), 0);
    let drawn = std::fs::read(format!("{}/tests/screens/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    // However the terminal cuts it in pieces.
    drawn.chunks(piece).for_each(|piece| view.process(piece));
    view
}

#[test]
fn only_the_prompt_is_the_prompt() {
    let holds = |text: &str| Prompt::Holds { text: text.into(), whole: true };
    let screens = [
        ("empty", Prompt::Empty),
        ("answered", Prompt::Empty),
        ("help", Prompt::Empty),
        ("draft", holds("olámundo")),
        ("command", holds("/mod")),
        ("shell", Prompt::Away),
        ("model", Prompt::Away),
        ("transcript", Prompt::Away),
        ("agents", Prompt::Away),
        ("permission", Prompt::Away),
        ("question", Prompt::Away),
    ];
    for (name, wanted) in screens {
        for piece in [1, 7, 100_000] {
            let view = draw(name, piece);
            assert_eq!(prompt(view.screen(), true, false), wanted, "{name}");
            assert_eq!(list_of_chats(view.screen()), name == "agents", "{name}");
        }
    }
}

/// The same program with `DISABLE_TELEMETRY=1`, which paints its own cursor.
#[test]
fn a_painted_cursor_is_a_cursor() {
    let holds = |text: &str| Prompt::Holds { text: text.into(), whole: true };
    let screens = [
        ("empty", Prompt::Empty),
        ("help", Prompt::Empty),
        ("draft", holds("olámundo")),
        ("draft-home", holds("olámundo")),
        ("one-home", holds("a")),
        ("two-lines", holds("olámundo")),
        ("command", holds("/mod")),
        ("shell", Prompt::Away),
        ("model", Prompt::Away),
        ("transcript", Prompt::Away),
        ("agents", Prompt::Away),
        ("permission", Prompt::Away),
        ("question", Prompt::Away),
        ("working", Prompt::Empty),
    ];
    for (name, wanted) in screens {
        for piece in [1, 7, 100_000] {
            let view = draw(&format!("painted/{name}"), piece);
            for focused in [true, false] {
                assert_eq!(prompt(view.screen(), focused, false), wanted, "{name} {focused}");
            }
            assert_eq!(list_of_chats(view.screen()), name == "agents", "{name}");
        }
    }
    // The person went to another window: the cursor is not painted.
    let view = draw("painted/away", 100_000);
    assert_eq!(prompt(view.screen(), false, false), Prompt::Empty);
    assert_eq!(prompt(view.screen(), true, false), Prompt::Away);
}

/// The example of what to write is dim only in the dark themes.
#[test]
fn an_example_is_not_what_the_person_wrote() {
    for theme in ["light", "light-daltonized", "light-ansi", "no-color"] {
        let view = draw(&format!("themes/{theme}"), 100_000);
        assert_eq!(prompt(view.screen(), true, true), Prompt::Empty, "{theme}");
        assert_eq!(prompt(view.screen(), true, false) == Prompt::Empty, theme != "no-color", "{theme}");
        let view = draw(&format!("themes/{theme}-typed"), 100_000);
        for untouched in [true, false] {
            assert_eq!(prompt(view.screen(), true, untouched), Prompt::Holds { text: "oi".into(), whole: true }, "{theme}");
        }
    }
}

/// With `CLAUDE_AX_SCREEN_READER=1` there are no lines around the prompt.
#[test]
fn the_mode_for_screen_readers_has_a_prompt() {
    let holds = |text: &str| Prompt::Holds { text: text.into(), whole: true };
    let screens = [
        ("empty", Prompt::Empty),
        ("answered", Prompt::Empty),
        ("working", Prompt::Empty),
        ("help", Prompt::Empty),
        ("draft", holds("olámundo")),
        ("draft-home", holds("olámundo")),
        ("two-lines", holds("olámundo")),
        ("command", holds("/mod")),
        ("shell", Prompt::Away),
        ("model", Prompt::Away),
        ("transcript", Prompt::Away),
        ("agents", Prompt::Away),
        ("permission", Prompt::Away),
        ("question", Prompt::Away),
    ];
    for (name, wanted) in screens {
        for piece in [1, 7, 100_000] {
            assert_eq!(prompt(draw(&format!("reader/{name}"), piece).screen(), true, false), wanted, "{name}");
        }
    }
}
