// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class DrawerTest {
  @Test
  fun theDrawerFollowsTheFingerWithinItsPeekAndWidth() {
    assertEquals(50f, drawerReveal(open = false, drag = 0f, width = 390f, peek = 50f))
    assertEquals(50f, drawerReveal(open = false, drag = -30f, width = 390f, peek = 50f))
    assertEquals(120f, drawerReveal(open = false, drag = -120f, width = 390f, peek = 50f))
    assertEquals(390f, drawerReveal(open = false, drag = -500f, width = 390f, peek = 50f))
    assertEquals(390f, drawerReveal(open = true, drag = -40f, width = 390f, peek = 50f))
    assertEquals(290f, drawerReveal(open = true, drag = 100f, width = 390f, peek = 50f))
    assertEquals(50f, drawerReveal(open = true, drag = 500f, width = 390f, peek = 50f))
  }

  @Test
  fun aLongDragOrASwipeTogglesTheDrawer() {
    assertTrue(drawerSettlesOpen(open = false, drag = -201f, velocity = 0f))
    assertTrue(drawerSettlesOpen(open = false, drag = -60f, velocity = -900f))
    assertFalse(drawerSettlesOpen(open = false, drag = -199f, velocity = 0f))
    assertFalse(drawerSettlesOpen(open = true, drag = 201f, velocity = 0f))
    assertFalse(drawerSettlesOpen(open = true, drag = 60f, velocity = 900f))
    assertTrue(drawerSettlesOpen(open = true, drag = 199f, velocity = 0f))
  }

  @Test
  fun aFlickTooShortLeavesTheDrawerAsItIs() {
    assertFalse(drawerSettlesOpen(open = false, drag = -49f, velocity = -900f))
    assertTrue(drawerSettlesOpen(open = true, drag = 49f, velocity = 900f))
    assertFalse(drawerSettlesOpen(open = false, drag = 60f, velocity = -900f))
  }

  @Test
  fun runtimesReadAsHoursMinutesSeconds() {
    assertEquals("0:00:00", formatRuntime(-5))
    assertEquals("27:01:09", formatRuntime(27 * 3600 + 69))
  }
}
