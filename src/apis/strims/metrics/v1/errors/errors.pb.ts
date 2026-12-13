// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only


/** The metrics service's error codes, 11000-11999. */
export enum ErrorCode {
  /** No code: the message alone says what failed. */
  UNDEFINED = 0,
  /** A path of a request's fields names no field of the snapshot. */
  UNKNOWN_FIELD = 11000,
}

