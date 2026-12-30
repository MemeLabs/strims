// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.settings

import java.math.BigInteger
import okio.ByteString.Companion.encodeUtf8
import okio.ByteString.Companion.toByteString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class ValidationTest {
  private fun check(f: (String) -> Boolean, good: List<String>, bad: List<String>) {
    for (s in good) assertEquals(s, true, f(s))
    for (s in bad) assertEquals(s, false, f(s))
  }

  // As src/lib/address.test.ts.
  @Test
  fun addresses() {
    check(
      ::isHostPort,
      listOf("127.0.0.1:1935", "0.0.0.0:1935", "[::]:1935", "a.b:65535", "localhost:1"),
      listOf(
        "",
        "127.0.0.1",
        ":1935",
        "host:",
        "host:+1935",
        "host:65536",
        "host:0",
        "a b:1935",
        "a/b:1935",
        "user@host:1935",
        "not an address",
      ),
    )
    check(
      ::isHostOptionalPort,
      listOf("ingress.strims.gg", "ingress.strims.gg:1935", "203.0.113.7", "[2001:db8::1]"),
      listOf(
        "",
        "rtmp://ingress.strims.gg",
        "ingress.strims.gg:",
        "ingress.strims.gg:0",
        "ingress.strims.gg:99999",
        "ingress strims",
        "not an address",
      ),
    )
    check(
      ::isHttpUrl,
      listOf("http://a", "https://cdn.strims.gg:8443/x", "HTTPS://A", "http://my_host/"),
      listOf("cdn.strims.gg", "ftp://a", "http:/a", "é", "http://", "not an address"),
    )
    check(::isWebSocketUrl, listOf("ws://a:1/key", "wss://strims.gg/key"), listOf("http://a", "wss://", ""))
    check(::isAddressLength, listOf("h".repeat(256)), listOf("h".repeat(257), "é".repeat(129)))
  }

  @Test
  fun rates() {
    val rates =
      mapOf(
        "50mbps" to 6_250_000L,
        "1.5 MiBps" to 1_572_864L,
        "1,000Kbps" to 125_000L,
        "0Bps" to 0L,
        "7 Bps" to 7L,
        // Too slow for a byte a second, but not unlimited.
        "0.001 kbps" to 1L,
      )
    for ((text, bytes) in rates) assertEquals(text, BigInteger.valueOf(bytes), parseRate(text))
    for (text in listOf("50", "mbps", "1,00Kbps", "-1Bps", "1.Bps", "5 parsecs")) assertNull(text, parseRate(text))
    assertNull(rateProblem("50mbps"))
    for (text in listOf("", "fast", "99999999TiBps")) assertNotNull(text, rateProblem(text))
    for (rate in listOf(0uL, 1uL, 1_000uL, 6_250_000uL, 1_572_864uL, ULong.MAX_VALUE)) {
      assertEquals(BigInteger(rate.toString()), parseRate(formatRate(rate)))
    }
  }

  @Test
  fun base32() {
    assertEquals("MZXW6YTBOI", "foobar".encodeUtf8().base32())
    for (n in 0..40) {
      val bytes = ByteArray(n) { (it * 37 + n).toByte() }.toByteString()
      if (n > 0) assertEquals(bytes, bytes.base32().decodeBase32())
    }
    assertEquals("foobar".encodeUtf8(), "MZXW6YTBOI======".decodeBase32())
    for (bad in listOf("", "mzxw", "MZ1W", "MZ=W")) assertNull(bad, bad.decodeBase32())
  }
}
