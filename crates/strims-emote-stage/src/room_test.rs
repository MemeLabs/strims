// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Tests panic on failure by design.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::testing::{bundle, defaults, delta, emote, modifier, own, png, sprite};

const RED: &str = ".this { background: red }";

fn names(room: &mut Room, emote: &str, typed: &[&str]) -> Vec<String> {
    let typed: Vec<String> = typed.iter().map(|&t| t.to_owned()).collect();
    let found = room.resolve(emote, &typed).unwrap();
    found
        .modifiers
        .iter()
        .map(|m| m.name().to_owned())
        .collect()
}

fn order(room: &Room, id: u64) -> u64 {
    room.modifiers[&id].value.order
}

#[test]
fn an_emotes_own_modifiers_come_before_those_typed() {
    let mut room = Room::new();
    let a = emote(
        7,
        "a",
        vec![defaults(&["x", "gone"]), own(RED), defaults(&["y"])],
    );
    let modifiers = ["x", "y", "z"].iter().zip(1..);
    let modifiers = modifiers.map(|(n, id)| modifier(id, n, RED)).collect();
    room.apply(bundle(vec![a], modifiers));
    assert_eq!(names(&mut room, "a", &[]), ["x", "css_7", "y"]);
    let typed = ["z", "x", "z", "none"];
    assert_eq!(names(&mut room, "a", &typed), ["x", "css_7", "y", "z"]);
    assert!(room.resolve("b", &[]).is_none());
    assert_eq!(room.problems(), []);
}

#[test]
fn a_delta_changes_what_it_names() {
    let mut room = Room::new();
    let emotes = vec![emote(1, "a", vec![]), emote(2, "b", vec![])];
    let modifiers = vec![
        modifier(11, "x", RED),
        modifier(12, "y", RED),
        modifier(13, "z", RED),
    ];
    room.apply(bundle(emotes, modifiers));
    let stamp = |room: &mut Room, name| room.resolve(name, &[]).map(|r| r.stamp);
    let (a, b) = (stamp(&mut room, "a"), stamp(&mut room, "b"));

    let mut next = delta(bundle(
        vec![emote(2, "c", vec![sprite(4, 400)])],
        vec![modifier(11, "x", ""), modifier(12, "y", "")],
    ));
    next.removed_ids = vec![12];
    room.apply(next);
    assert_eq!(stamp(&mut room, "a"), a);
    assert_eq!(stamp(&mut room, "b"), None);
    assert!(stamp(&mut room, "c") > b);
    // One that's changed keeps its place in the order; one that comes back
    // goes last.
    assert!(order(&room, 11) < order(&room, 13));
    assert!(order(&room, 13) < order(&room, 12));

    room.apply(bundle(vec![emote(3, "d", vec![])], vec![]));
    assert_eq!(room.emote_names.keys().collect::<Vec<_>>(), ["d"]);
    assert_eq!(room.modifiers.len(), 0);
    let one = size_of_emote(&emote(3, "d", vec![]));
    assert_eq!(room.bytes, one);
}

#[test]
fn the_later_of_two_with_a_name_counts() {
    let mut room = Room::new();
    let emotes = vec![emote(9, "a", vec![]), emote(1, "a", vec![sprite(2, 100)])];
    room.apply(bundle(emotes, vec![]));
    assert!(room.resolve("a", &[]).unwrap().sprite.is_some());
}

#[test]
fn a_refused_sheet_is_told_of_once_and_left_out() {
    let mut room = Room::new();
    let modifiers = vec![
        modifier(1, "bad", "body { color: red }"),
        modifier(2, "odd", ".this { text-indent: 3px }"),
        modifier(3, "unused", "}"),
    ];
    room.apply(bundle(vec![emote(4, "a", vec![own("}")])], modifiers));
    for _ in 0..2 {
        assert_eq!(names(&mut room, "a", &["bad", "odd"]), ["odd"]);
    }
    let problems: Vec<_> = room.problems().iter().map(|p| p.name.as_str()).collect();
    assert_eq!(problems, ["a", "bad", "odd"]);
    assert!(room.problems()[2].what.contains("text-indent"));
}

#[test]
fn own_styles_go_after_all_modifiers_by_name() {
    let names = ["", "_x", "0", "9a", "a", "Aa", "ab", "B", "peepoHappyA"];
    let orders: Vec<u64> = names.iter().map(|n| after_modifiers(n)).collect();
    assert!(orders.is_sorted(), "{orders:?}");
    assert!(orders[0] > u64::from(u32::MAX));
}

#[test]
fn a_room_is_bounded() {
    let mut room = Room::new();
    let mut big = |id: u64, bytes: usize| {
        let mut e = emote(id, &format!("e{id}"), vec![]);
        e.images[0].data = png(1, 1);
        e.images[0].data.resize(bytes, 0);
        room.apply(delta(bundle(vec![e], vec![])));
        (room.bytes, room.resolve(&format!("e{id}"), &[]).is_some())
    };
    let half = MAX_ROOM_BYTES / 2;
    assert!(big(1, half).1);
    assert!(!big(2, half).1);
    assert!(big(3, half / 2).1);
    // In place of the first one.
    let (bytes, fits) = big(1, half + half / 4);
    assert!(fits && bytes <= MAX_ROOM_BYTES);

    let mut room = Room::new();
    let many = (0..MAX_ENTRIES as u64 + 9).map(|id| modifier(id, &format!("m{id}"), ""));
    room.apply(bundle(vec![], many.collect()));
    assert_eq!(room.modifiers.len(), MAX_ENTRIES);

    let mut room = Room::new();
    let mut a = emote(1, "a", vec![]);
    a.images = vec![a.images[0].clone(); MAX_IMAGES + 3];
    let bad = (0..MAX_PROBLEMS as u64 + 9).map(|id| modifier(id, &format!("m{id}"), "}"));
    room.apply(bundle(vec![a], bad.collect()));
    let typed: Vec<String> = room.modifier_names.keys().cloned().collect();
    assert_eq!(room.resolve("a", &typed).unwrap().images.len(), MAX_IMAGES);
    assert_eq!(room.problems().len(), MAX_PROBLEMS);

    let mut many = modifier(1, "m", "");
    let assets = &mut many.style_sheet.as_mut().unwrap().assets;
    *assets = (0..MAX_IMAGES + 3)
        .map(|i| strims_proto::chat::v1::style_sheet::Asset {
            name: i.to_string(),
            ..assets[0].clone()
        })
        .collect();
    room.apply(bundle(vec![], vec![many]));
    assert_eq!(room.modifiers[&1].value.assets.len(), MAX_IMAGES);
}
