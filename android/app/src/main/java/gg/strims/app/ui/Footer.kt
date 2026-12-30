// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import gg.strims.app.R

@Composable
fun Footer(vertical: Boolean, onHome: () -> Unit, onSearch: () -> Unit, onSettings: () -> Unit, modifier: Modifier) {
  val icons =
    @Composable {
      FooterButton(Icons.list, tr(R.string.layout_footer_allNetworks), onHome)
      FooterButton(Icons.search, tr(R.string.common_search), onSearch)
      FooterButton(Icons.user, tr(R.string.layout_header_settings), onSettings)
    }
  if (vertical) {
    Column(
      modifier.background(Colors.layoutFooter),
      Arrangement.SpaceEvenly,
      Alignment.CenterHorizontally,
    ) { icons() }
  } else {
    Row(
      modifier.background(Colors.layoutFooter),
      Arrangement.SpaceEvenly,
      Alignment.CenterVertically,
    ) { icons() }
  }
}

@Composable
private fun FooterButton(icon: ImageVector, label: String, onClick: () -> Unit) =
  Icon(
    icon,
    Modifier.semantics { contentDescription = label }
      .clickable(role = Role.Button, onClick = onClick)
      .padding(10.dp)
      .size(28.dp),
  )
