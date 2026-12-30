// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gg.strims.app.R
import gg.strims.app.session.DirectoryItem
import gg.strims.app.session.label
import gg.strims.app.session.parseEmbed
import gg.strims.app.session.search
import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.Listing.Embed
import gg.strims.network.v1.directory.Listing.Embed.Service
import gg.strims.network.v1.directory.Network
import gg.strims.network.v1.directory.NetworkListingsItem

/** Finds streams in every network by title or channel, or by a link to one elsewhere, over the whole screen while [open]. */
@Composable
fun Search(
  open: Boolean,
  listings: List<DirectoryItem>,
  embedNetwork: Network,
  onOpen: (DirectoryItem) -> Unit,
  onClose: () -> Unit,
  initialQuery: String = "",
) =
  AnimatedVisibility(
    open,
    enter = slideInVertically(tween(200)) { it },
    exit = slideOutVertically(tween(200)) { it },
  ) {
    var query by rememberSaveable { mutableStateOf(initialQuery) }
    val results = remember(query, listings) { listings.search(query) }
    val embed = remember(query) { parseEmbed(query) }
    val link = embed?.let { DirectoryItem(embedNetwork, NetworkListingsItem(listing = Listing(embed = it))) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    // Taps between the results stay off the directory below.
    Column(Modifier.fillMaxSize().background(Colors.layoutBody).pointerInput(Unit) {}.imePadding()) {
      Row(
        Modifier.fillMaxWidth().background(Colors.layoutFooter).height(48.dp).padding(start = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
      ) {
        SearchBox(
          query,
          { query = it },
          Modifier.weight(1f).focusRequester(focus),
          onSearch = { (link ?: results.firstOrNull())?.let(onOpen) },
        )
        Text(tr(R.string.cancel), Modifier.clickable(role = Role.Button, onClick = onClose).padding(8.dp, 12.dp))
      }
      if (embed != null) {
        EmbedResult(embed) { link?.let(onOpen) }
      } else {
        LazyColumn(Modifier.weight(1f)) {
          items(results, key = { "${it.network.id}/${it.item.id}" }) { Result(it) { onOpen(it) } }
        }
      }
    }
  }

@Composable
private fun SearchBox(value: String, onChange: (String) -> Unit, modifier: Modifier, onSearch: () -> Unit) =
  BasicTextField(
    value,
    onChange,
    modifier.semantics { contentDescription = "Search" },
    textStyle = textStyle(color = Colors.inputText),
    cursorBrush = SolidColor(Colors.inputText),
    singleLine = true,
    keyboardOptions =
      KeyboardOptions(
        capitalization = KeyboardCapitalization.None,
        autoCorrectEnabled = false,
        imeAction = ImeAction.Search,
      ),
    keyboardActions = KeyboardActions(onSearch = { onSearch() }),
    decorationBox = { field ->
      val shape = RoundedCornerShape(4.dp)
      Row(
        Modifier.height(32.dp)
          .clip(shape)
          .background(Colors.input)
          .border(1.dp, Color.Black.copy(alpha = 0.25f), shape)
          .padding(horizontal = 8.dp),
        Arrangement.spacedBy(8.dp),
        Alignment.CenterVertically,
      ) {
        Box(Modifier.weight(1f)) {
          if (value.isEmpty()) Text(tr(R.string.directory_searchPlaceholder), color = Colors.inputPlaceholder)
          field()
        }
        Icon(Icons.search, Modifier.size(16.dp))
      }
    },
  )

@Composable
private fun Result(item: DirectoryItem, onOpen: () -> Unit) {
  val snippet = item.item.snippet ?: return
  Row(
    Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = onOpen).padding(10.dp),
    Arrangement.spacedBy(8.dp),
    Alignment.CenterVertically,
  ) {
    SnippetImage(snippet.channel_logo, Modifier.size(32.dp).clip(CircleShape))
    Column(Modifier.weight(1f), Arrangement.spacedBy(6.4.dp)) {
      val title = snippet.title.trim()
      if (title.isNotEmpty()) Text(title, size = 14.4.sp, maxLines = 1)
      if (snippet.channel_name.isNotEmpty()) Text(snippet.channel_name, size = 14.4.sp, maxLines = 1)
    }
  }
}

@Composable
private fun EmbedResult(embed: Embed, onOpen: () -> Unit) {
  val logo =
    when (embed.service) {
      Service.DIRECTORY_LISTING_EMBED_SERVICE_ANGELTHUMP -> R.drawable.angelthump
      Service.DIRECTORY_LISTING_EMBED_SERVICE_YOUTUBE -> R.drawable.youtube
      else -> R.drawable.twitch
    }
  Row(
    Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = onOpen).padding(10.dp),
    Arrangement.spacedBy(8.dp),
    Alignment.CenterVertically,
  ) {
    Image(painterResource(logo), null, Modifier.size(32.dp))
    Text(listOfNotNull(R.string.directory_embed, embed.label).map { tr(it) }.joinToString(" "))
  }
}
