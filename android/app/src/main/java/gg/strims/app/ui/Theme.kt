// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp

/** The web UI's dark theme (src/components/Theme.scss), by its tokens' names. */
object Colors {
  val landingHeader = Color(0xFF181D24)
  val landingForm = Color(0xFF222933)
  val landingTitle = Color(0xFFD5D5D5)
  val landingTagline = Color(0xFFBBBBBB)
  val landingRevision = Color(0xFF4A5565)
  val landingProfile = Color(0xFF2C3542)
  val landingProfileBorder = Color(0xFF364252)
  val landingProfileText = Color(0xFFC8C8C8)
  val landingProfileDetail = Color(0xFFA2A2A2)
  val link = Color(0xFF00C2FF)
  val text = Color(0xFFD5D5D5)
  val layoutBody = Color(0xFF222933)
  val layoutFooter = Color(0xFF364252)
  val layoutChat = Color(0xFF2C3542)
  val chatHeaderBorder = Color.White.copy(alpha = 0.1f)
  val layoutPlayer = Color(0xFF0B1017)
  val videoMetaBorder = Color(0xFF121822)
  val videoMetaViewers = Color(0xFFE26F3F)
  val videoMetaToggle = Color(0xFFA0A0A0)
  val playerError = Color(0xFFC44B4B)
  val bodyForeground = Color(0xFF2C3542)
  val error = Color(0xFFAA0000)
  val errorBorder = Color(0xFF860000)
  val input = Color(0xFF222933)
  val inputFocus = Color(0xFF282F3A)
  val inputText = Color(0xFFD2D2D2)
  val inputPlaceholder = Color(0xFF868686)
  val accordion = Color.Black.copy(alpha = 0.05f)
  val toggleOn = Color(0xFF009100)
  val toggleOff = Color(0xFF222933)
  val toggleThumb = Color(0xFF3E4857)
  val buttonPrimary = Color(0xFF007200)
  val userCount = Color(0xFF008000)
}

fun textStyle(size: TextUnit = 16.sp, color: Color = Colors.text) =
  TextStyle(
    color = color,
    fontSize = size,
    lineHeight = 1.125.em,
    lineHeightStyle =
      LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.None),
  )

@Composable
fun Text(
  text: String,
  modifier: Modifier = Modifier,
  size: TextUnit = 16.sp,
  color: Color = Colors.text,
  maxLines: Int = Int.MAX_VALUE,
) = BasicText(text, modifier, textStyle(size, color), overflow = TextOverflow.Ellipsis, maxLines = maxLines)
