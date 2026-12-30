// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.player

/** Text a stream carries: its publisher's subtitles, and the captions within its video. */
enum class CaptionKind {
  Subtitles,
  Captions,
}

/** The kind to show for the viewer's [choice] (null: none), the other when the stream has only it. */
internal fun shownCaptions(choice: CaptionKind?, kinds: List<CaptionKind>): CaptionKind? =
  if (choice == null || choice in kinds) choice else kinds.firstOrNull()

/** What the captions button turns to after [shown]: off, then each kind. */
internal fun nextCaptions(shown: CaptionKind?, kinds: List<CaptionKind>): CaptionKind? =
  if (shown == null) kinds.firstOrNull() else kinds.getOrNull(kinds.indexOf(shown) + 1)
