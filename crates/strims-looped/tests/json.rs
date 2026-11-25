// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The weights file: round trips, a file as a stdlib Python writer emits
//! it, and the malformed files the loader refuses.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::{Gen, random_net};
use strims_looped::{Error, Loops, Mask, Net};

fn weights_path(err: &Error) -> &str {
    match err {
        Error::Weights { path, .. } => path,
        e => panic!("expected a weights error, got {e}"),
    }
}

#[test]
fn a_net_survives_a_json_round_trip() {
    let mut g = Gen(5);
    let mut net = random_net(
        &mut g,
        6,
        2,
        &[3, 1],
        &[(2, 3, 5), (0, 1, 4), (1, 2, 0)],
        Loops {
            c: 2,
            lin: 3,
            div: 7,
            log2: 1,
        },
        2,
    );
    let mut layers = net.layers().to_vec();
    layers[0].heads[0].scale = 0.1;
    layers[0].heads[1].mask = Mask::Causal;
    let awkward = [
        5e-324,
        -0.0,
        1.0 / 3.0,
        1e300,
        -2.2250738585072014e-308,
        1e-7,
        123456789.0,
    ];
    for (w, &x) in layers[2].w1.data.iter_mut().zip(&awkward) {
        *w = x;
    }
    net = Net::new(
        net.d(),
        net.embedding().clone(),
        layers,
        net.loop_rule(),
        net.readout().clone(),
    )
    .unwrap()
    .with_meta("schema", "a/1")
    .with_meta("note", "\"quoted\" \\ tab\t line\n bell\u{7} caf\u{e9}");

    let text = net.to_json();
    let back = Net::from_json(&text).unwrap();
    assert_eq!(back, net);
    assert_eq!(back.to_json(), text);
    assert_eq!(back.weight_count(), net.weight_count());
    assert_eq!(back.meta("schema"), Some("a/1"));
    assert_eq!(back.meta("note"), net.meta("note"));
}

/// What `json.dump` writes for a two-field net: integers in the data,
/// scale and mask left to their defaults, a `meta` note.
const PYTHON: &str = r#"{"format": "strims-looped/1", "d": 2, "numeric": 1, "categorical": [2],
 "out": 1, "loops": {"c": 1, "lin": 0, "div": 1, "log2": 0},
 "embedding": {"bias": {"shape": [2], "data": [1, 0]},
  "numeric": {"shape": [1, 2], "data": [0.0, 1.0]},
  "tables": [{"shape": [2, 2], "data": [0, 0, 0.5, -0.5]}]},
 "layers": [{"d_k": 4, "d_hidden": 3,
  "heads": [{"q": {"shape": [2, 4], "data": [0, 0, 0, 0, 0, 0, 0, 0]},
             "k": {"shape": [2, 4], "data": [0, 0, 0, 0, 0, 0, 0, 0]},
             "v": {"shape": [2, 4], "data": [0, 0, 0, 0, 0, 0, 0, 0]}}],
  "o": {"shape": [4, 2], "data": [0, 0, 0, 0, 0, 0, 0, 0]},
  "w1": {"shape": [3, 2], "data": [0, 0, 0, 0, 0, 0]}, "b1": {"shape": [3], "data": [0, 0, 0]},
  "w2": {"shape": [2, 3], "data": [0, 0, 0, 0, 0, 0]}, "b2": {"shape": [2], "data": [0, 0]}}],
 "readout": {"w": {"shape": [1, 2], "data": [1.5, 2.5e-1]}, "b": {"shape": [1], "data": [-1]}},
 "meta": {"writer": "meter.py", "version": [1, 2], "note": "caf\u00e9 \ud83d\ude00"}}"#;

#[test]
fn a_file_as_python_writes_it_loads() {
    let net = Net::from_json(PYTHON).unwrap();
    assert_eq!(net.d(), 2);
    assert_eq!(net.numeric_fields(), 1);
    assert_eq!(net.categorical_fields(), 1);
    assert_eq!(net.out_len(), 1);
    let head = &net.layers()[0].heads[0];
    assert_eq!(head.scale, 0.5);
    assert_eq!(head.mask, Mask::None);
    // 2 + 2 + 4 + (3·8 + 1) + 8 + 6 + 3 + 6 + 2 + 2 + 1
    assert_eq!(net.weight_count(), 61);
}

#[test]
fn meta_gives_its_top_level_strings_as_notes() {
    let net = Net::from_json(PYTHON).unwrap();
    assert_eq!(net.meta("writer"), Some("meter.py"));
    assert_eq!(net.meta("note"), Some("caf\u{e9} \u{1f600}"));
    // A value that isn't a string is no note.
    assert_eq!(net.meta("version"), None);
    assert_eq!(net.meta("schema"), None);
    let nested = PYTHON.replace("\"meta\": {", "\"meta\": {\"inner\": {\"schema\": \"x\"}, ");
    assert_eq!(Net::from_json(&nested).unwrap().meta("schema"), None);
    // A meta that isn't an object holds none, and loads as before.
    let head = PYTHON.split("\n \"meta\"").next().unwrap();
    for other in ["3", "\"writer\"", "[\"writer\", \"x\"]", "null"] {
        let net = Net::from_json(&format!("{head}\n \"meta\": {other}}}")).unwrap();
        assert_eq!(net.meta("writer"), None, "{other}");
        assert_eq!(net.weight_count(), 61);
    }
}

fn refused(edit: impl Fn(&str) -> String) -> Error {
    let text = edit(PYTHON);
    Net::from_json(&text).unwrap_err()
}

#[test]
fn a_wrong_format_tag_is_refused() {
    let err = refused(|s| s.replace("strims-looped/1", "strims-looped/2"));
    assert_eq!(weights_path(&err), "format");
    let err = refused(|s| s.replace("\"format\": \"strims-looped/1\", ", ""));
    assert_eq!(weights_path(&err), "format");
    assert!(err.to_string().contains("missing"), "{err}");
}

#[test]
fn a_later_format_with_keys_of_its_own_is_refused_by_its_tag() {
    let err = refused(|s| {
        s.replace(
            "\"format\": \"strims-looped/1\",",
            "\"format\": \"strims-looped/2\", \"tokens\": 4,",
        )
    });
    assert_eq!(weights_path(&err), "format");
    assert!(err.to_string().contains("strims-looped/2"), "{err}");
    let err = refused(|s| s.replace("\"d\": 2,", "\"d\": 2, \"tokens\": 4,"));
    assert_eq!(weights_path(&err), "tokens");
}

#[test]
fn a_shape_with_more_values_than_usize_counts_is_refused() {
    // big² overflows usize on every target.
    let big = 1usize << (usize::BITS / 2);
    let err = refused(|s| {
        s.replace("\"d\": 2,", &format!("\"d\": {big},"))
            .replace("\"categorical\": [2]", &format!("\"categorical\": [{big}]"))
            .replace(
                "{\"shape\": [2, 2], \"data\": [0, 0, 0.5, -0.5]}",
                &format!("{{\"shape\": [{big}, {big}], \"data\": [0, 0, 0.5, -0.5]}}"),
            )
    });
    assert_eq!(weights_path(&err), "embedding.tables[0]");
    assert!(err.to_string().contains("more values"), "{err}");
}

#[test]
fn a_duplicate_key_is_found_among_many() {
    let keys = (0..20_000)
        .map(|i| format!("\"k{i}\": {i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let many = PYTHON.replace("\"meta\": {", &format!("\"meta\": {{{keys}, "));
    let net = Net::from_json(&many).unwrap();
    assert_eq!(net.weight_count(), 61);
    let dup = PYTHON.replace("\"meta\": {", &format!("\"meta\": {{{keys}, \"k7\": 0, "));
    let at = dup.rfind("\"k7\"").unwrap();
    match Net::from_json(&dup) {
        Err(Error::Json { offset, reason }) => {
            assert_eq!((offset, reason), (at, "duplicate key"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_tensor_of_the_wrong_shape_is_refused() {
    let err = refused(|s| s.replacen("\"shape\": [2, 4]", "\"shape\": [2, 3]", 1));
    assert_eq!(weights_path(&err), "layers[0].heads[0].q");
    let err = refused(|s| s.replace("\"o\": {\"shape\": [4, 2]", "\"o\": {\"shape\": [2, 4]"));
    assert_eq!(weights_path(&err), "layers[0].o");
    let err = refused(|s| s.replace("\"data\": [0, 0, 0]}", "\"data\": [0, 0]}"));
    assert_eq!(weights_path(&err), "layers[0].b1");
    let err = refused(|s| s.replace("\"categorical\": [2]", "\"categorical\": [3]"));
    assert_eq!(weights_path(&err), "embedding.tables[0]");
    let err = refused(|s| s.replace("\"categorical\": [2]", "\"categorical\": [2, 2]"));
    assert_eq!(weights_path(&err), "embedding.tables");
    let err = refused(|s| s.replace("\"d\": 2,", "\"d\": 2.0,"));
    assert_eq!(weights_path(&err), "d");
}

#[test]
fn bad_values_and_keys_are_refused() {
    let err = refused(|s| s.replace("[1.5, 2.5e-1]", "[1.5, 1e400]"));
    assert_eq!(weights_path(&err), "readout.w.data[1]");
    let err = refused(|s| s.replace("\"div\": 1", "\"div\": 0"));
    assert_eq!(weights_path(&err), "loops.div");
    let err = refused(|s| s.replace("\"d_k\": 4,", "\"d_k\": 4, \"dk\": 4,"));
    assert_eq!(weights_path(&err), "layers[0].dk");
    let err = refused(|s| s.replace("\"v\": {", "\"mask\": \"casual\", \"v\": {"));
    assert_eq!(weights_path(&err), "layers[0].heads[0].mask");
    let err = refused(|s| s.replace("\"c\": 1,", "\"c\": -1,"));
    assert_eq!(weights_path(&err), "loops.c");
}

#[test]
fn text_that_is_not_json_is_refused() {
    for (text, offset) in [
        ("", 0),
        ("{\"format\": ", 11),
        ("{\"a\": 1,}", 8),
        ("{\"a\": NaN}", 6),
        ("{\"a\": 01}", 7),
        ("{\"a\": 1} x", 9),
        ("{\"a\": 1, \"a\": 2}", 9),
        ("[1.]", 3),
        ("\"\\ud800\"", 7),
    ] {
        match Net::from_json(text) {
            Err(Error::Json { offset: at, .. }) => assert_eq!(at, offset, "{text}"),
            other => panic!("{text}: {other:?}"),
        }
    }
    let deep = "[".repeat(100) + &"]".repeat(100);
    assert!(matches!(Net::from_json(&deep), Err(Error::Json { .. })));
}
