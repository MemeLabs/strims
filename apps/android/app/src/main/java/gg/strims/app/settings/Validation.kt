// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.settings

import gg.strims.app.Phrase
import gg.strims.app.R
import java.math.BigDecimal
import java.math.BigInteger
import java.math.RoundingMode
import java.net.URI
import okio.Buffer
import okio.ByteString

// What the settings take, as the web's forms do (src/lib/validation.ts,
// src/lib/address.ts and src/pages/Settings/VNIC.tsx).

val validName = Regex("[A-Za-z0-9_]{3,20}")
val validNetworkName = Regex("[A-Za-z0-9_.-]{3,20}")

/** The longest address the node takes, in UTF-8 bytes. */
private const val MAX_ADDRESS_BYTES = 256

fun isAddressLength(address: String): Boolean = address.encodeToByteArray().size <= MAX_ADDRESS_BYTES

private fun isHost(host: String) = Regex("[\\x21-\\x7e]+").matches(host) && host.none { it in "/?#@" }

private fun isPort(port: String) = Regex("[0-9]+").matches(port) && port.toIntOrNull() in 1..0xffff

/** A listen address: a host, then `:` and a port (`[::]:1935`). */
fun isHostPort(address: String): Boolean {
  val i = address.lastIndexOf(':')
  return i >= 0 && isHost(address.substring(0, i)) && isPort(address.substring(i + 1))
}

/** A host with an optional port, which a trailing `:` and digits must be. */
fun isHostOptionalPort(address: String): Boolean =
  isHostPort(address) || (isHost(address) && !Regex(".*:[0-9]*").matches(address))

fun isHttpUrl(address: String): Boolean = isUrl(address, "http", "https")

fun isWebSocketUrl(address: String): Boolean = isUrl(address, "ws", "wss")

private fun isUrl(address: String, vararg schemes: String): Boolean {
  val uri = runCatching { URI(address) }.getOrNull() ?: return false
  return uri.scheme?.lowercase() in schemes && !(uri.host ?: uri.rawAuthority).isNullOrEmpty()
}

private val rateUnits: Map<String, BigInteger> = buildMap {
  "KMGT".forEachIndexed { i, prefix ->
    val binary = BigInteger.ONE.shiftLeft(10 * (i + 1))
    val decimal = BigInteger.TEN.pow(3 * (i + 1))
    put("${prefix}iBps", binary)
    put("${prefix}Bps", decimal)
    for (unit in listOf("${prefix}ibps", "${prefix}ibps".lowercase())) put(unit, binary.shiftRight(3))
    for (unit in listOf("${prefix}bps", "${prefix}bps".lowercase())) put(unit, decimal.shiftRight(3))
  }
  put("Bps", BigInteger.ONE)
}

private val ratePattern =
  Regex("([0-9]{1,3}(?:,[0-9]{3})+|[0-9]+)(\\.[0-9]+)?\\s*(${rateUnits.keys.joinToString("|")})")

/** The largest rate the config holds. */
private val maxRate = BigInteger(ULong.MAX_VALUE.toString())

/**
 * The bytes a second [text] says, such as `50mbps` or `1.5 MiBps`, to the
 * nearest and at least one for a rate above zero, which is no limit; null if
 * it's no rate.
 */
fun parseRate(text: String): BigInteger? {
  val (whole, fraction, unit) = ratePattern.matchEntire(text.trim())?.destructured ?: return null
  val exact = BigDecimal(whole.replace(",", "") + fraction) * BigDecimal(rateUnits.getValue(unit))
  val rate = exact.setScale(0, RoundingMode.HALF_UP).toBigInteger()
  return if (rate.signum() == 0 && exact.signum() > 0) BigInteger.ONE else rate
}

/** The shortest exact way to say [rate], bytes a second. */
fun formatRate(rate: ULong): String {
  val n = BigInteger(rate.toString())
  return rateUnits.entries
    .filter { (_, size) -> n.mod(size).signum() == 0 }
    .map { (unit, size) -> "${n / size}$unit" }
    .minBy { it.length }
}

fun rateProblem(text: String): Phrase? {
  if (text.isBlank()) return Phrase(R.string.settings_form_valueRequired)
  val rate = parseRate(text) ?: return Phrase(R.string.settings_vnic_rateInvalid)
  return if (rate > maxRate) Phrase(R.string.settings_vnic_rateTooLarge) else null
}

private const val BASE32 = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"

/** RFC 4648 base32, unpadded. */
fun ByteString.base32(): String = buildString {
  var bits = 0
  var count = 0
  for (i in 0 until size) {
    bits = (bits shl 8) or (this@base32[i].toInt() and 0xff)
    count += 8
    while (count >= 5) {
      count -= 5
      append(BASE32[(bits shr count) and 31])
    }
    bits = bits and ((1 shl count) - 1)
  }
  if (count > 0) append(BASE32[(bits shl (5 - count)) and 31])
}

/** The bytes of RFC 4648 base32, padded or not; null if it's none. */
fun String.decodeBase32(): ByteString? {
  if (!Regex("[A-Z2-7]+=*").matches(this)) return null
  val out = Buffer()
  var bits = 0
  var count = 0
  for (c in trimEnd('=')) {
    bits = (bits shl 5) or BASE32.indexOf(c)
    count += 5
    if (count >= 8) {
      count -= 8
      out.writeByte(bits shr count)
      bits = bits and ((1 shl count) - 1)
    }
  }
  return out.readByteString()
}
