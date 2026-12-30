// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import gg.strims.app.R
import gg.strims.app.session.DirectoryItem
import gg.strims.network.v1.directory.ListingSnippet
import gg.strims.network.v1.directory.ListingSnippetImage
import gg.strims.network.v1.directory.NetworkListingsItem
import java.text.NumberFormat
import kotlin.math.roundToLong

fun formatNumber(n: Long): String {
  for ((unit, scale) in listOf("B" to 1e9, "M" to 1e6, "K" to 1e3)) {
    if (n >= scale) return NumberFormat.getInstance().format((n / (scale / 10)).roundToLong() / 10.0) + unit
  }
  return NumberFormat.getInstance().format(n)
}

/** Whether [SnippetImage]s load. Off, each leaves its place empty. */
internal val LocalImagesLoad = compositionLocalOf { true }

@Composable
fun DirectoryGrid(listings: List<DirectoryItem>, onOpen: (DirectoryItem) -> Unit) {
  LazyVerticalGrid(
    GridCells.Adaptive(250.dp),
    Modifier.fillMaxSize().background(Colors.layoutBody),
    contentPadding = PaddingValues(10.dp),
    horizontalArrangement = Arrangement.spacedBy(10.dp),
    verticalArrangement = Arrangement.spacedBy(10.dp),
  ) {
    items(listings, { "${it.network.id}/${it.item.id}" }) { DirectoryTile(it.item) { onOpen(it) } }
  }
}

@Composable
private fun DirectoryTile(item: NetworkListingsItem, onOpen: () -> Unit) {
  val snippet = item.snippet ?: ListingSnippet()
  Column(Modifier.shadow(3.dp)) {
    val name = snippet.title.trim().ifEmpty { snippet.channel_name }
    Box(Modifier.clickable(role = Role.Button, onClick = onOpen).semantics { contentDescription = name }) {
      SnippetImage(snippet.thumbnail, Modifier.fillMaxWidth().aspectRatio(16f / 9).background(Color.Black))
      if (snippet.user_count > 0) {
        Text(
          tr(
            R.string.directory_viewerCount,
            "count" to snippet.user_count,
            "shown" to formatNumber(snippet.user_count),
          ),
          Modifier.align(Alignment.BottomStart)
            .padding(3.2.dp)
            .clip(RoundedCornerShape(4.dp))
            .background(Color.Black.copy(alpha = 0.7f))
            .padding(horizontal = 6.4.dp, vertical = 1.6.dp),
          12.8.sp,
          Color.White,
        )
      }
    }
    Row(
      Modifier.fillMaxWidth().background(Colors.bodyForeground).padding(8.dp),
      Arrangement.spacedBy(8.dp),
      Alignment.CenterVertically,
    ) {
      SnippetImage(snippet.channel_logo, Modifier.size(48.dp).clip(CircleShape))
      Column(Modifier.weight(1f), Arrangement.spacedBy(6.4.dp)) {
        val title = snippet.title.trim()
        if (title.isNotEmpty()) Text(title, size = 14.4.sp, maxLines = 1)
        if (snippet.channel_name.isNotEmpty()) Text(snippet.channel_name, size = 14.4.sp, maxLines = 1)
      }
      Row(
        Modifier.clip(RoundedCornerShape(6.4.dp))
          .background(Colors.userCount)
          .padding(horizontal = 4.8.dp, vertical = 1.6.dp),
        Arrangement.spacedBy(1.6.dp),
        Alignment.CenterVertically,
      ) {
        Text(formatNumber(item.user_count.toLong()), color = Color.White)
        Icon(Icons.user, Modifier.size(16.dp), Color.White)
      }
    }
  }
}

@Composable
internal fun SnippetImage(source: ListingSnippetImage?, modifier: Modifier) {
  if (!LocalImagesLoad.current) return Box(modifier)
  val monkey = painterResource(R.drawable.monkey)
  // Coil loads another array anew, whatever it holds.
  val data = remember(source?.image?.data_) { source?.image?.data_?.toByteArray() }
  AsyncImage(
    data ?: source?.url?.ifEmpty { null },
    contentDescription = null,
    modifier,
    fallback = monkey,
    contentScale = ContentScale.Crop,
  )
}
