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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

@Composable
fun Footer(vertical: Boolean, onHome: () -> Unit, modifier: Modifier) {
  val icons = @Composable {
    Icon(
      Icons.list,
      Modifier.semantics { contentDescription = "All networks" }
        .clickable(role = Role.Button, onClick = onHome)
        .padding(10.dp)
        .size(28.dp),
    )
    for (icon in listOf(Icons.search, Icons.user)) Icon(icon, Modifier.padding(10.dp).size(28.dp))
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
