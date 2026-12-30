// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

pub const TESTS: &[Test] = &[
    ("chat_draws_messages", chat_draws_messages),
    ("completions_follow_the_word", completions_follow_the_word),
    ("whispers_show", whispers_show),
];

fn chat_draws_messages(app: &adw::Application) {
    let window = story(app, "Chat/Room");
    let text = until("the combo", || {
        let text = chat_text(&window);
        text.contains("7× combo").then_some(text)
    });
    assert!(
        !text.contains("6×"),
        "a combo replaces the one it continues: {text}"
    );
    assert!(text.contains("héllo wörld 🎉 ünïcode is fine"), "{text}");
    assert!(text.contains("tahley waves"), "{text}");
    assert_eq!(
        text.matches("soadsoap:").count(),
        3,
        "a run names its author once: {text}"
    );
    assert!(!text.contains('`'), "{text}");

    // The text is drawn where the scrollbar says, however it was measured
    // before it had a size.
    let view = get::<gtk::TextView>(&window, "the text", |_| true);
    settle(300);
    let drawn = f64::from(view.visible_rect().y() + view.top_margin());
    let value = view.vadjustment().unwrap().value();
    assert!(
        (drawn - value).abs() < 2.0,
        "drawn at {drawn}, scrolled to {value}"
    );

    // A pane shorter than the text shows its end.
    window.set_default_size(420, 320);
    until("the newest message stays in view", || {
        let a = view.vadjustment()?;
        let drawn = f64::from(view.visible_rect().y() + view.top_margin());
        let end = a.upper() - a.page_size();
        (end > 50.0 && (a.value() - end).abs() < 2.0 && (drawn - end).abs() < 2.0).then_some(())
    });
    window.destroy();
}

fn completions_follow_the_word(app: &adw::Application) {
    let window = story(app, "Chat/Completions");
    let shown =
        |name: &str| find::<gtk::Label>(&window, &|l| l.label() == name && l.is_mapped()).is_some();
    until("completions", || {
        ["ComfyApe", "ComfyFerret"]
            .iter()
            .all(|n| shown(n))
            .then_some(())
    });
    let input = get::<gtk::Entry>(&window, "the message", |_| true);
    input.set_text("hi ComfyF");
    input.set_position(-1);
    until("one is left", || {
        (shown("ComfyFerret") && !shown("ComfyApe")).then_some(())
    });
    input.set_text("hi there");
    input.set_position(-1);
    until("none is left", || (!shown("ComfyFerret")).then_some(()));
    window.destroy();
}

fn whispers_show(app: &adw::Application) {
    let window = story(app, "Chat/Whispers");
    until("the whispers", || {
        let text = chat_text(&window);
        (text.contains("are you around later?") && text.contains("bringing snacks")).then_some(())
    });
    window.destroy();
}
