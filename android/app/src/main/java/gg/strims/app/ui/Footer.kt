// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

@Composable
fun Footer() =
  Row(
    Modifier.fillMaxWidth().height(48.dp).background(Colors.layoutFooter),
    Arrangement.SpaceEvenly,
    Alignment.CenterVertically,
  ) {
    for (icon in listOf(Icons.list, Icons.search, Icons.user)) {
      Icon(icon, Modifier.padding(horizontal = 10.dp).size(28.dp))
    }
  }
