// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import com.squareup.wire.WireEnum
import gg.strims.app.rpc.RpcException

/** Every API's error codes, each in a range of its own (strims-proto's build/errors.rs). */
private val errorCodes: List<(Int) -> WireEnum?> =
  listOf(
    gg.strims.network.v1.errors.ErrorCode::fromValue,
    gg.strims.rpc.errors.ErrorCode::fromValue,
    gg.strims.dao.v1.errors.ErrorCode::fromValue,
    gg.strims.node.errors.ErrorCode::fromValue,
    gg.strims.network.v1.directory.errors.ErrorCode::fromValue,
    gg.strims.chat.v1.errors.ErrorCode::fromValue,
    gg.strims.video.v1.errors.ErrorCode::fromValue,
    gg.strims.auth.v1.errors.ErrorCode::fromValue,
    gg.strims.transfer.v1.errors.ErrorCode::fromValue,
    gg.strims.replication.v1.errors.ErrorCode::fromValue,
    gg.strims.debug.v1.errors.ErrorCode::fromValue,
    gg.strims.metrics.v1.errors.ErrorCode::fromValue,
  )

/** The message and, for a node's error, its code: `listing not found (4000 LISTING_NOT_FOUND)`. Null if it has none. */
internal val Throwable.text: String?
  get() {
    val message = message?.takeIf(String::isNotBlank) ?: return null
    val code = (this as? RpcException)?.code ?: 0
    if (code == 0) return message
    val name = errorCodes.firstNotNullOfOrNull { it(code) }
    return if (name == null) "$message ($code)" else "$message ($code $name)"
  }
