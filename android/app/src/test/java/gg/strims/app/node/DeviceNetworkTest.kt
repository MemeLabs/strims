// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.node

import java.net.InetAddress
import org.junit.Assert.assertEquals
import org.junit.Test

class DeviceNetworkTest {
  private fun address(ip: String, temporary: Boolean = false, deprecated: Boolean = false) =
    DeviceAddress(InetAddress.getByName(ip), temporary, deprecated)

  private fun pick(vararg addresses: DeviceAddress, current: String? = null) =
    listenAddresses(addresses.toList(), setOfNotNull(current?.let(InetAddress::getByName))).map { it.hostAddress }

  @Test
  fun oneAddressOfEachFamilyThatPeersReach() {
    val v4 = address("192.168.1.5")
    val stable = address("2001:db8::1")
    val temporary = address("2001:db8::2", temporary = true)
    val old = address("2001:db8::3", temporary = true, deprecated = true)
    val unreachable = arrayOf(address("127.0.0.1"), address("169.254.1.1"), address("fe80::1"), address("fd00::1"))
    assertEquals(emptyList<String>(), pick(*unreachable))
    assertEquals(listOf("192.168.1.5", "2001:db8:0:0:0:0:0:2"), pick(*unreachable, v4, stable, old, temporary))
    assertEquals(listOf("2001:db8:0:0:0:0:0:1"), pick(old, stable))
    // Links run on the one in use.
    assertEquals(listOf("2001:db8:0:0:0:0:0:3"), pick(temporary, old, current = "2001:db8::3"))
    assertEquals(listOf("2001:db8:0:0:0:0:0:2"), pick(temporary, current = "2001:db8::3"))
  }
}
