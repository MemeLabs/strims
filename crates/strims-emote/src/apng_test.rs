// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Tests panic on failure by design.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::path::Path;

use proptest::prelude::*;

use super::*;
use crate::Image;

fn data(path: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).unwrap()
}

fn sample(name: &str) -> Vec<u8> {
    data(&format!("tests/data/apng/{name}.png"))
}

fn base64(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for four in text.as_bytes().chunks(4) {
        let digits = four.iter().filter_map(|c| match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        });
        let digits: Vec<u8> = digits.collect();
        let bits = (0..4).fold(0u32, |n, i| {
            n << 6 | u32::from(*digits.get(i).unwrap_or(&0))
        });
        out.extend(&bits.to_be_bytes()[1..digits.len()]);
    }
    out
}

/// Chromium's own decoding of each file, from hack/emote-compare/apng.py.
#[test]
fn frames_are_chromiums() {
    let expected: serde_json::Value =
        serde_json::from_slice(&data("tests/data/apng/expected.json")).unwrap();
    for (name, expected) in expected.as_object().unwrap() {
        let file = match name.as_str() {
            "rain" | "snow" => data(&format!("../../assets/chat/modifiers/{name}.png")),
            name => sample(name),
        };
        let (frames, turns) = read(&file).unwrap();
        let repeats = expected["repeats"].as_u64();
        assert_eq!(turns.map(u64::from), repeats.map(|n| n + 1), "{name}");
        let wanted = expected["frames"].as_array().unwrap();
        assert_eq!(frames.len(), wanted.len(), "{name}");
        for (i, ((texture, ms), want)) in frames.iter().zip(wanted).enumerate() {
            let want_ms = want["ms"].as_f64().unwrap();
            let shown = if want_ms <= 10.0 { 100.0 } else { want_ms };
            assert!((ms - shown).abs() < 0.5, "{name} {i}: {ms} ms, not {shown}");
            if let Some(means) = want["means"].as_array() {
                let mut sums = [0.0; 16];
                for (p, at) in texture.data().as_chunks::<4>().0.iter().zip(0..) {
                    let quarter = at / 64 / 32 * 2 + at % 64 / 32;
                    for c in 0..4 {
                        sums[quarter * 4 + c] += f64::from(p[c]) / 1024.0;
                    }
                }
                for (sum, mean) in sums.iter().zip(means) {
                    assert!(
                        (sum - mean.as_f64().unwrap()).abs() < 0.6,
                        "{name} {i}: {sums:?}, not {means:?}"
                    );
                }
                continue;
            }
            let want = base64(want["rgba"].as_str().unwrap());
            assert_eq!(texture.data().len(), want.len());
            for (at, (p, q)) in texture
                .data()
                .as_chunks::<4>()
                .0
                .iter()
                .zip(want.as_chunks::<4>().0)
                .enumerate()
            {
                let [r, g, b, a] = *q;
                let q = [times(r, a), times(g, a), times(b, a), a];
                let near = p.iter().zip(q).all(|(p, q)| p.abs_diff(q) <= 2);
                assert!(near, "{name} {i} at {at}: {p:?}, not {q:?}");
            }
        }
    }
}

#[test]
fn frames_show_for_their_time() {
    let forever = Image::from_png(&sample("whole")).unwrap();
    let red = |image: &Image, t: Ms| {
        let shown = image.at(t);
        assert!(!shown.is_animated());
        crate::Textures::new()
            .part(&shown, crate::image::Part::whole(&shown, 0))
            .unwrap()
            .data()[0]
    };
    let (a, b, c) = (
        red(&forever, 0.0),
        red(&forever, 100.0),
        red(&forever, 200.0),
    );
    assert_eq!([a, b, c], [230, 0, 5]);
    for turn in [0.0, 1.0, 7.0, 1e8] {
        let t = turn * 300.0;
        let shown = [t, t + 99.9, t + 100.0, t + 299.9].map(|t| red(&forever, t));
        assert_eq!(shown, [a, a, b, c], "{turn}");
        let next =
            [t, t + 100.0, t + 250.0].map(|t| forever.next_change(t).unwrap() - turn * 300.0);
        assert_eq!(next, [100.0, 200.0, 300.0]);
    }

    // Frames of 100, 100, 11, 30 and 33 1/3 ms, twice.
    let twice = Image::from_png(&sample("times")).unwrap();
    assert_eq!(
        [0.0, 150.0, 205.0, 215.0, 245.0, 280.0].map(|t| red(&twice, t)),
        [0, 50, 100, 150, 200, 0]
    );
    let end = 2.0 * (241.0 + 100.0 / 3.0);
    assert!(twice.next_change(end - 60.0).is_some());
    assert_eq!(twice.next_change(end - 1.0), None);
    assert_eq!([red(&twice, end - 1.0), red(&twice, end + 1e7)], [200, 200]);
    assert_eq!(twice.next_change(end + 1e7), None);
}

/// A PNG that says it has `frames` of `side` by `side`, and holds none whole.
fn claims(side: u32, frames: u32) -> Vec<u8> {
    let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], data: &[u8]| {
        file.extend((data.len() as u32).to_be_bytes());
        file.extend(kind);
        file.extend(data);
        file.extend([0; 4]);
    };
    let side = side.to_be_bytes();
    chunk(b"IHDR", &[&side[..], &side, &[8, 6, 0, 0, 0]].concat());
    if frames > 1 {
        chunk(b"acTL", &[frames.to_be_bytes(), [0; 4]].concat());
    }
    chunk(b"IDAT", &[0x78, 0x9c, 0, 0]);
    chunk(b"IEND", &[]);
    mend(&mut file);
    file
}

#[test]
fn files_are_bounded() {
    let error = |file: &[u8]| Image::from_png(file).unwrap_err();
    assert_eq!(error(&claims(40_000, 1)), PngError::TooLarge);
    assert_eq!(error(&claims(3000, 1)), PngError::TooLarge);
    assert_eq!(error(&claims(8, MAX_FRAMES + 1)), PngError::TooLarge);
    assert_eq!(error(&claims(256, 200)), PngError::TooLarge);
    assert_eq!(error(&claims(8, 4)), PngError::Damaged);
    assert_eq!(error(b""), PngError::Damaged);
    let whole = sample("whole");
    assert_eq!(error(&whole[..whole.len() / 2]), PngError::Damaged);
}

#[test]
fn a_palette_of_any_length_is_survived() {
    let with_palette = |length: usize| {
        let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, data) in [
            (b"IHDR", vec![0, 0, 0, 1, 0, 0, 0, 1, 8, 3, 0, 0, 0]),
            (b"PLTE", vec![9; length]),
            // One pixel, uncompressed: no filter, then the first colour.
            (
                b"IDAT",
                vec![0x78, 1, 1, 2, 0, 0xfd, 0xff, 0, 0, 0, 2, 0, 1],
            ),
            (b"IEND", vec![]),
        ] {
            file.extend((data.len() as u32).to_be_bytes());
            file.extend(kind);
            file.extend(data);
            file.extend([0; 4]);
        }
        mend(&mut file);
        Image::from_png(&file).map(|_| ())
    };
    assert_eq!(with_palette(3), Ok(()));
    assert_eq!(with_palette(3 * 256), Ok(()));
    for length in [0, 1, 2, 4, 5, 3 * 256 + 1, 3 * 257, 3 * 300] {
        assert_eq!(with_palette(length), Err(PngError::Damaged), "{length}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn a_damaged_file_is_survived(
        name in prop::sample::select(vec!["over", "previous", "split", "interlaced", "palette", "deep", "times"]),
        damage in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..5),
        cut in any::<prop::sample::Index>(),
    ) {
        let mut file = sample(name);
        for (at, value) in damage {
            let at = at.index(file.len());
            file[at] = value;
        }
        mend(&mut file);
        let _ = Image::from_png(&file);
        file.truncate(cut.index(file.len()));
        let _ = Image::from_png(&file);
    }
}

/// Puts the chunks' checksums right, so that what they hold is read.
fn mend(file: &mut [u8]) {
    let mut at = 8;
    while let Some(head) = file.get(at..at + 4) {
        let length = u32::from_be_bytes(head.try_into().unwrap()) as usize;
        let Some(end) = at
            .checked_add(length + 8)
            .filter(|end| end + 4 <= file.len())
        else {
            return;
        };
        let mut crc = u32::MAX;
        for byte in &file[at + 4..end] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    crc >> 1 ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        file[end..end + 4].copy_from_slice(&(!crc).to_be_bytes());
        at = end + 4;
    }
}
