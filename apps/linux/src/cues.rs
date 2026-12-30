// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A stream's subtitles and captions, and the ones that show.

use std::collections::BTreeMap;
use std::ops::Range;
use std::time::Duration;

use strims_video::text::CueKind;

/// The most cues held; past it the oldest go.
const MAX_CUES: usize = 512;
/// The most characters a cue shows.
const MAX_TEXT: usize = 1000;
/// The most lines that show at once.
const MAX_LINES: usize = 8;

/// The cues of one stream, on its timeline.
#[derive(Debug, Default)]
pub struct Cues {
    held: BTreeMap<u64, Cue>,
    /// The stream has had subtitles, and captions.
    seen: (bool, bool),
}

#[derive(Debug)]
struct Cue {
    kind: CueKind,
    at: Range<Duration>,
    text: String,
}

impl Cues {
    pub fn add(&mut self, id: u64, kind: CueKind, at: Range<Duration>, text: &str) {
        match kind {
            CueKind::Subtitles => self.seen.0 = true,
            CueKind::Captions => self.seen.1 = true,
        }
        let text = text.chars().take(MAX_TEXT).collect();
        self.held.insert(id, Cue { kind, at, text });
        while self.held.len() > MAX_CUES {
            self.held.pop_first();
        }
    }

    /// Ends a cue sooner than it said.
    pub fn end(&mut self, id: u64, end: Duration) {
        if let Some(cue) = self.held.get_mut(&id) {
            cue.at.end = end.max(cue.at.start);
        }
    }

    /// Drops the cues that ended before `now`.
    pub fn evict(&mut self, now: Duration) {
        self.held.retain(|_, cue| cue.at.end >= now);
    }

    /// Drops them all: the timeline starts over.
    pub fn clear(&mut self) {
        self.held.clear();
    }

    /// The kinds the stream has had.
    pub fn kinds(&self) -> Vec<CueKind> {
        [
            (self.seen.0, CueKind::Subtitles),
            (self.seen.1, CueKind::Captions),
        ]
        .into_iter()
        .filter_map(|(seen, kind)| seen.then_some(kind))
        .collect()
    }

    /// What `kind` shows at `now`, the earliest first.
    pub fn text(&self, kind: CueKind, now: Duration) -> String {
        let lines: Vec<&str> = self
            .held
            .values()
            .filter(|cue| cue.kind == kind && cue.at.contains(&now))
            .flat_map(|cue| cue.text.lines())
            .take(MAX_LINES)
            .collect();
        lines.join("\n")
    }
}

/// The kind that shows of a stream's `kinds` for a viewer's choice: the
/// other's when the stream has only it.
pub fn shown(choice: Option<CueKind>, kinds: &[CueKind]) -> Option<CueKind> {
    let choice = choice?;
    let has = kinds.contains(&choice);
    if has {
        Some(choice)
    } else {
        kinds.first().copied()
    }
}

/// The choice after what shows now: off, then each of the stream's kinds.
pub fn next(shown: Option<CueKind>, kinds: &[CueKind]) -> Option<CueKind> {
    let Some(shown) = shown else {
        return kinds.first().copied();
    };
    let at = kinds.iter().position(|k| *k == shown)?;
    kinds.get(at + 1).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: fn(u64) -> Duration = Duration::from_secs;

    #[test]
    fn cues_show_in_their_time() {
        let mut cues = Cues::default();
        cues.add(1, CueKind::Subtitles, S(1)..S(5), "one\ntwo");
        cues.add(2, CueKind::Captions, S(1)..S(5), "[music]");
        cues.add(3, CueKind::Subtitles, S(2)..S(5), "three");
        assert_eq!(cues.text(CueKind::Subtitles, S(0)), "");
        assert_eq!(cues.text(CueKind::Subtitles, S(1)), "one\ntwo");
        assert_eq!(cues.text(CueKind::Subtitles, S(2)), "one\ntwo\nthree");
        assert_eq!(cues.text(CueKind::Captions, S(2)), "[music]");
        cues.end(1, S(3));
        assert_eq!(cues.text(CueKind::Subtitles, S(3)), "three");
        cues.evict(S(4));
        assert_eq!(cues.held.len(), 2);
        cues.clear();
        assert_eq!(cues.kinds(), [CueKind::Subtitles, CueKind::Captions]);
    }

    #[test]
    fn cues_are_bounded() {
        let mut cues = Cues::default();
        for id in 0..2_000 {
            cues.add(id, CueKind::Captions, S(0)..S(9), &"x\n".repeat(5_000));
        }
        assert_eq!(cues.held.len(), MAX_CUES);
        assert_eq!(
            cues.text(CueKind::Captions, S(1)).lines().count(),
            MAX_LINES
        );
    }

    #[test]
    fn the_choice_cycles_through_what_the_stream_has() {
        let (subtitles, captions) = (CueKind::Subtitles, CueKind::Captions);
        let both = [subtitles, captions];
        assert_eq!(next(None, &both), Some(subtitles));
        assert_eq!(next(Some(subtitles), &both), Some(captions));
        assert_eq!(next(Some(captions), &both), None);
        assert_eq!(shown(Some(subtitles), &[captions]), Some(captions));
        assert_eq!(shown(Some(subtitles), &[]), None);
        assert_eq!(shown(None, &both), None);
    }
}
