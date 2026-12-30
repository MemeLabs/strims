// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app

import gg.strims.app.rpc.RpcException
import java.io.IOException
import org.junit.Assert.assertEquals
import org.junit.Test

class ErrorCodesTest {
  @Test
  fun aNodesErrorSaysItsCode() {
    assertEquals("listing not found (4000 LISTING_NOT_FOUND)", RpcException("listing not found", 4000).text)
    assertEquals("odd (999999)", RpcException("odd", 999_999).text)
    assertEquals("plain", RpcException("plain", 0).text)
    assertEquals(null, RpcException("", 4000).text)
    assertEquals("connection closed", IOException("connection closed").text)
  }
}
