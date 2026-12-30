// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp

/** The web UI's dark theme (src/components/Theme.scss), by its tokens' names. */
object Colors {
  val landingHeader = Color(0xFF181D24)
  val landingForm = Color(0xFF222933)
  val landingPage = Color(0xFF364252)
  val landingTitle = Color(0xFFD5D5D5)
  val landingTagline = Color(0xFFBBBBBB)
  val landingRevision = Color(0xFF4A5565)
  val landingRevisionWide = Color(0xFF6B6B6B)
  val pairingToken = Color(0xFF222933)
  val pairingTokenInput = Color(0xFF444F5E)
  val pairingTokenText = Color(0xFFCBCBCB)
  val pairingTokenPlaceholder = Color(0xFFBBBBBB)
  val pairingTokenValid = Color(0xFF009500)
  val pairingTokenInvalid = Color(0xFFB51A1A)
  val scannerClose = Color(0xFFF1F1F1)
  val notification = Color(0xFF181D24)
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
  val inputDisabled = Color(0xFF1E252F)
  val inputTextDisabled = Color(0xFFA0A0A0)
  val controlBorder = Color.White.copy(alpha = 0.15f)
  val selectItem = Color(0xFF333C49)
  val formLabel = Color(0xFF2D3542)
  val formLabelBorder = Color.White.copy(alpha = 0.05f)
  val formButtonSet = Color(0xFF333C49)
  val table = Color(0xFF2D3542)
  val tableHeader = Color(0xFF333C49)
  val tableBorder = Color.White.copy(alpha = 0.1f)
  val tableMenuDivider = Color(0xFF384250)
  val label = Color(0xFF1E252F)
  val settingsNav = Color(0xFF181D24)
  val settingsNavActive = Color(0xFF222933)
  val accordion = Color.Black.copy(alpha = 0.05f)
  val toggleOn = Color(0xFF009100)
  val toggleOff = Color(0xFF222933)
  val toggleThumb = Color(0xFF3E4857)
  val buttonPrimary = Color(0xFF007200)
  val networkNav = Color(0xFF181D24)
  val networkGem = Color(0xFF008000)
  val networkAlone = Color(0xFF5C5C5C)
  val networkPeers = Color(0xFF53535F)
  val networkTooltip = Color(0xFF0A0C0F)
  val modal = Color(0xFF121822)
  val modalDetail = Color(0xFF868686)
  val modalDescription = Color(0xFF868686)
  val iconBorder = Color(0xFF364252)
  val userCount = Color(0xFF008000)
  val chatAuthor = Color(0xFF222933)
  val chatPresence = Color(0xFF4A5565)
  val chatHighlight = Color(0xFF002547)
  val chatHighlightBorder = Color(0xFF082C4D)
  val chatSent = Color(0xFF384250)
  val chatTagged = Color(0xFF384250)
  val chatFailed = Color(0xFF730000)
  val chatFailedBorder = Color(0xFFB51A1A)
  val chatTag = Color(0xFF333C49)
  val chatTime = Color(0xFFA0A0A0)
  val chatGreenText = Color(0xFF6CA528)
  val chatHiddenEmote = Color(0xFF868686)
  val chatResume = Color(0xFFE2E2E2)
  val chatMenu = Color(0xFF282F3A)
  val chatMenuText = Color(0xFFCBCBCB)
  val chatMenuHeading = Color(0xFFBBBBBB)
  val chatMenuMuted = Color(0xFFA0A0A0)
  val chatTabBorder = Color.White.copy(alpha = 0.25f)
  val chatTabActive = Color(0xFF384250)
  val chatSettingsLegend = Color(0xFFAEAEAE)
  val chatOnline = Color(0xFFCBCBCB)
  val chatOffline = Color(0xFF384250)
  val navIndicator = Color(0xFFFFDFCE)
  val badge = Color(0xFFDD0000)
  val composerBorder = Color(0xFF364252)
  val composerText = Color(0xFFC8C8C8)
  val composerPlaceholder = Color(0xFFA2A2A2)
  val emoteMenu = Color(0xFF1E252F)
  val emoteMenuControl = Color(0xFF2D3542)
  val emoteMenuNav = Color(0xFF151C26)
  val emoteMenuNavIcon = Color(0xFFA0A0A0)
  val emoteMenuNavFocus = Color(0xFFF1F1F1)
  val contextMenu = Color(0xFF121822)
  val contextMenuItem = Color(0xFFC3C3C3)
  val contextMenuDisabled = Color.White.copy(alpha = 0.4f)
  val contextMenuIcon = Color(0xFFBBBBBB)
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
  align: TextAlign = TextAlign.Unspecified,
) = BasicText(text, modifier, textStyle(size, color).copy(textAlign = align), overflow = TextOverflow.Ellipsis, maxLines = maxLines)
