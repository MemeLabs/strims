// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package gg.strims.app.player

import android.graphics.SurfaceTexture
import android.os.Looper
import android.view.Surface
import androidx.media3.common.C
import androidx.media3.test.utils.robolectric.ShadowMediaCodecConfig
import androidx.test.core.app.ApplicationProvider
import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.node.DeviceAddress
import gg.strims.app.node.DeviceNetwork
import gg.strims.app.node.LocalNode
import gg.strims.app.node.followNetworks
import gg.strims.app.rpc.Frontend
import gg.strims.app.rpc.SIGN_IN_TIMEOUT
import gg.strims.app.rpc.SvcTest
import gg.strims.app.rpc.freePort
import gg.strims.app.rpc.required
import gg.strims.app.session.DirectoryItem
import gg.strims.app.session.Invite
import gg.strims.app.session.ListingsMap
import gg.strims.app.session.Session
import gg.strims.app.session.fold
import gg.strims.app.session.shown
import gg.strims.app.ui.ProfileFormValues
import gg.strims.app.session.root
import gg.strims.auth.v1.SignUpRequest
import gg.strims.network.v1.CreateInvitationRequest
import gg.strims.network.v1.CreateNetworkFromInvitationRequest
import gg.strims.network.v1.CreateServerRequest
import gg.strims.network.v1.bootstrap.BootstrapClientWebSocketOptions
import gg.strims.network.v1.bootstrap.CreateBootstrapClientRequest
import gg.strims.network.v1.directory.FrontendWatchListingsRequest
import gg.strims.network.v1.directory.Listing
import gg.strims.network.v1.directory.ListingSnippet
import gg.strims.video.v1.HLSEgressConfig
import gg.strims.video.v1.HLSEgressSetConfigRequest
import gg.strims.video.v1.VideoChannelCreateRequest
import gg.strims.video.v1.VideoIngressConfig
import gg.strims.video.v1.VideoIngressGetChannelURLRequest
import gg.strims.video.v1.VideoIngressSetConfigRequest
import java.io.File
import java.net.Inet4Address
import java.net.InetAddress
import java.net.NetworkInterface
import java.net.Socket
import java.nio.ByteBuffer
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.catch
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeNotNull
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** The player against a node that serves what ffmpeg publishes to it. The decoders are fakes. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class StreamPlayerTest : SvcTest() {
  @get:Rule val codecs: ShadowMediaCodecConfig = ShadowMediaCodecConfig.withAllDefaultSupportedCodecs()
  @get:Rule val files = TemporaryFolder()

  private var hls = 0
  private var links = 0

  override fun flags(): Array<String> {
    hls = freePort()
    links = freePort()
    return arrayOf(
      "--server",
      "hls=127.0.0.1:$hls",
      "--serve",
      "hls=hls",
      "--ffmpeg",
      "ffmpeg",
      "--renditions",
      "240p30@200k",
      "--server",
      "links=127.0.0.1:$links",
      "--serve",
      "links=links",
    )
  }

  private val scope = CoroutineScope(Dispatchers.Main.immediate + SupervisorJob())
  private var publisher: Process? = null
  private var played: StreamPlayer? = null

  private val caster =
    object : Caster {
      override val state = MutableStateFlow(CastState(listOf(CastDevice("1", "TV"))))

      override fun search(active: Boolean) {}

      override suspend fun cast(device: CastDevice?, swarmUri: String, url: String, title: String): Phrase? {
        state.update { it.copy(device = "TV", casting = swarmUri) }
        return null
      }

      override fun stop() = state.update { it.copy(device = null, casting = null) }
    }

  @After
  fun stopPublishing() {
    publisher?.destroyForcibly()
    scope.cancel()
  }

  @Test
  fun `qualities, captions and casting`() {
    assumeTrue(runCatching { ProcessBuilder("ffmpeg", "-version").start().waitFor() }.getOrNull() == 0)
    connect().use { frontend ->
      val rtmp = channel(frontend)
      publisher = publish(stream(), subtitles(), rtmp)

      var listings: ListingsMap = emptyMap()
      scope.launch {
        frontend.directory
          .watchListings(FrontendWatchListingsRequest())
          .catch {} // The connection closes under it.
          .collect { listings = listings.fold(it.events) }
      }
      fun item(): DirectoryItem? = listings.shown().firstOrNull()
      await("both renditions") { item()?.item?.snippet?.renditions?.size == 2 }

      val player = StreamPlayer(ApplicationProvider.getApplicationContext(), scope, caster)
      played = player
      val state = player.state
      player.player.setVideoSurface(Surface(SurfaceTexture(0)))
      // The fake audio decoder gives AAC for PCM, too little of it to ever be ready.
      player.player.trackSelectionParameters =
        player.player.trackSelectionParameters.buildUpon().setTrackTypeDisabled(C.TRACK_TYPE_AUDIO, true).build()
      player.setViewport(390, 220)
      player.open(frontend, item()!!)

      await("the smaller rendition to play") { state.value.playing }
      val (large, small) = state.value.qualities
      assertEquals(listOf("480p H.264", "240p H.264"), listOf(large.label, small.label))
      assertEquals(small.id, state.value.quality)

      player.pickQuality(large.id)
      await("the picked rendition") { state.value.playing && state.value.aspectRatio > 0 && height(player) == 480 }
      assertEquals(large.id, state.value.pickedQuality)

      await("subtitles, which start late, to be found") { CaptionKind.Subtitles in state.value.captionKinds }
      assertNull(state.value.captions)
      player.cycleCaptions()
      assertEquals(CaptionKind.Subtitles, state.value.captions)
      await("a subtitle") { state.value.cues.any { "subtitle" in "${it.text}" } }

      await("captions to be found") { CaptionKind.Captions in state.value.captionKinds }
      player.cycleCaptions()
      assertEquals(CaptionKind.Captions, state.value.captions)
      await("a caption") { state.value.cues.any { "CAPTION" in "${it.text}" } }
      player.cycleCaptions()
      assertNull(state.value.captions)
      await("no captions") { state.value.cues.isEmpty() }

      player.cast(CastDevice("1", "TV"))
      await("the cast to fail") { state.value.castError != null }
      assertEquals(Phrase(R.string.player_castUnserved), state.value.castError)
      fun serveAt(address: String) = runBlocking {
        frontend.hlsEgress.setConfig(HLSEgressSetConfigRequest(HLSEgressConfig(true, address)))
      }
      // The node's playlists are at a loopback address, which no other device can reach.
      serveAt("")
      player.cast(CastDevice("1", "TV"))
      await("the other failure") { state.value.castError != Phrase(R.string.player_castUnserved) }
      await("the cast to fail") { state.value.castError != null }
      assertEquals(Phrase(R.string.player_castUnreachable, "host" to "127.0.0.1:$hls"), state.value.castError)
      serveAt("http://192.0.2.1:$hls")
      player.cast(CastDevice("1", "TV"))
      await("the cast") { state.value.casting }
      await("the player to stop") { !state.value.playing }
      player.stopCasting()
      await("the player to resume") { state.value.playing }

      val gone = Listing.Media(mime_type = item()!!.item.listing!!.media!!.mime_type, swarm_uri = "magnet:?xt=gone")
      player.open(frontend, item()!!.let { it.copy(item = it.item.copy(listing = Listing(media = gone))) })
      await("a choice of renditions") { state.value.qualities.size == 2 }
      player.pickQuality("gone")
      await("another to play for the one that can't") { state.value.quality == small.id && state.value.playing }
      assertEquals(emptyList<Rendition>(), state.value.qualities)
      assertNull(state.value.pickedQuality)
      assertNull(state.value.failure)

      // A swarm no one is in sends nothing, and gives way to one that does.
      val listing = item()!!.item
      val empty = small.swarmUri.replace(swarmId(small.swarmUri).takeLast(6), "aaaaaa")
      val silent = listing.snippet!!.renditions.single { it.swarm_uri == small.swarmUri }.copy(swarm_uri = empty)
      val renditions = listing.snippet!!.renditions + silent
      player.open(frontend, item()!!.copy(item = listing.copy(snippet = listing.snippet!!.copy(renditions = renditions))))
      await("a choice of renditions") { state.value.qualities.size == 3 }
      player.pickQuality(swarmId(empty))
      await("the silent one") { state.value.quality == swarmId(empty) }
      await("another to play for it") { state.value.quality == small.id && state.value.playing }
      player.release()
    }
  }

  @Test
  fun `this device's own node plays a stream of a network it joins`() {
    val library = System.getenv("STRIMS_MOBILE")
    assumeNotNull(library)
    System.setProperty("uniffi.component.strims_mobile.libraryOverride", library!!)
    connect().use { frontend ->
      val rtmp = channel(frontend)
      publisher = publish(stream(), subtitles(), rtmp)
      val invite = runBlocking {
        val key = frontend.profile.get().profile?.key?.public_.required().hex()
        val address = BootstrapClientWebSocketOptions("ws://127.0.0.1:$links/$key")
        val server = frontend.bootstrap.createClient(CreateBootstrapClientRequest(websocket_options = address))
        val network = frontend.networks.list().networks.single().id
        val req =
          CreateInvitationRequest(network_id = network, bootstrap_client_id = server.bootstrap_client.required().id)
        Invite.parse(frontend.networks.createInvitation(req).invitation.required().encodeByteString().base64())!!
      }

      val node = LocalNode(File(files.root, "phone.redb"))
      val session = Session(files.newFolder("profiles"), node)
      runBlocking(Dispatchers.Default) { session.signUp(ProfileFormValues("viewer", "hunter2", "", true)) }
      assertNull(session.state.value.error)
      val phone = session.state.value.frontend!!

      // It listens on the device's network, a metered one, as that changes.
      val wifi = DeviceNetwork(1, listOf(DeviceAddress(InetAddress.getByName("10.255.255.1"))), metered = true)
      val networks = MutableStateFlow<DeviceNetwork?>(null)
      val following = scope.launch { followNetworks(networks, phone.webRtc) }
      fun listening() = runBlocking { phone.webRtc.getListen().sockets.filter { !it.draining }.map { it.address } }
      assertTrue(listening().single().startsWith("127.0.0.1:"))
      val hosts = NetworkInterface.getNetworkInterfaces().toList().flatMap { it.inetAddresses.toList() }
      val host = hosts.firstOrNull { it is Inet4Address && !it.isLoopbackAddress && !it.isLinkLocalAddress }
      assumeNotNull(host)
      networks.value = wifi // An address the device doesn't have fails until the next.
      networks.value = wifi.copy(addresses = listOf(DeviceAddress(host!!)))
      await("a socket on the network") { listening().single().startsWith("${host.hostAddress}:") }
      val first = listening()
      networks.value = networks.value!!.copy(id = 2)
      await("another on the next network") { listening() != first }
      following.cancel()
      runBlocking(Dispatchers.Default) { node.setNetwork(wifi) }

      runBlocking(Dispatchers.Default) {
        phone.networks.createNetworkFromInvitation(
          CreateNetworkFromInvitationRequest(alias = "viewer", invitation_bytes = invite.encode(invite.servers))
        )
      }

      var listings: ListingsMap = emptyMap()
      scope.launch {
        phone.directory
          .watchListings(FrontendWatchListingsRequest())
          .catch {} // The connection closes under it.
          .collect { listings = listings.fold(it.events) }
      }
      fun item() = listings.shown().firstOrNull { it.item.listing?.media != null }
      await("the stream's listing") { item() != null }
      val player = StreamPlayer(ApplicationProvider.getApplicationContext(), scope, caster)
      played = player
      player.player.setVideoSurface(Surface(SurfaceTexture(0)))
      player.player.trackSelectionParameters =
        player.player.trackSelectionParameters.buildUpon().setTrackTypeDisabled(C.TRACK_TYPE_AUDIO, true).build()
      player.open(phone, item()!!)
      await("the stream to play") { player.state.value.playing }
      val start = player.player.currentPosition
      await("two seconds of it") { player.player.currentPosition > start + 2_000 }
      fun behind() = player.player.bufferedPosition - player.player.currentPosition
      player.togglePlaying()
      await("the stream to go on without it") { behind() > 5_000 }
      player.togglePlaying()
      await("it to return to live") { player.state.value.playing && behind() < 3_000 }
      player.release()

      // The profile stays on the device, and signs in with its key.
      session.signOut()
      runBlocking(Dispatchers.Default) {
        node.stop()
        val again = Session(File(files.root, "profiles"), node)
        assertTrue(again.signIn(again.state.value.linkedProfiles.single()))
        assertNull(again.state.value.error)
        assertEquals("viewer", again.state.value.profile?.name)
        again.signOut()
        node.stop()
      }
    }
  }

  private fun height(player: StreamPlayer) = player.player.videoSize.height

  /** Runs the main thread, whose clock stands still otherwise, in real time until [f]. */
  private fun await(what: String, f: () -> Boolean) {
    val end = System.nanoTime() + TimeUnit.SECONDS.toNanos(20)
    var last = System.nanoTime()
    while (!f()) {
      check(System.nanoTime() < end) { "$what didn't come: ${played?.state?.value}" }
      Thread.sleep(10)
      val now = System.nanoTime()
      shadowOf(Looper.getMainLooper()).idleFor((now - last) / 1_000_000, TimeUnit.MILLISECONDS)
      last += (now - last) / 1_000_000 * 1_000_000
    }
  }

  /** Makes a channel, and gives the address to publish to it at. */
  private fun channel(frontend: Frontend): String = runBlocking {
    frontend.auth.signUp(SignUpRequest(name = "tester", password = "hunter2"), SIGN_IN_TIMEOUT)
    val network = frontend.networks.createServer(CreateServerRequest(name = "streams")).network.required()
    val root = network.root().required()
    val snippet = ListingSnippet(title = "test")
    val channel =
      frontend.videoChannels.create(VideoChannelCreateRequest(directory_listing_snippet = snippet, network_key = root.key))
    val port = freePort()
    frontend.hlsEgress.setConfig(HLSEgressSetConfigRequest(HLSEgressConfig(enabled = false)))
    val config = VideoIngressConfig(enabled = true, server_addr = "127.0.0.1:$port")
    frontend.videoIngress.setConfig(VideoIngressSetConfigRequest(config))
    val url = frontend.videoIngress.getChannelURL(VideoIngressGetChannelURLRequest(channel.channel.required().id)).url
    awaitPort(port)
    url
  }

  private fun ffmpeg(vararg args: String): Process =
    ProcessBuilder("ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-y", *args)
      .redirectErrorStream(true)
      .redirectOutput(File(files.root, "ffmpeg.log"))
      .start()

  /** Subtitles from 12 s on. */
  private fun subtitles(): File {
    fun time(s: Int) = "00:%02d:%02d,000".format(s / 60, s % 60)
    val cues = (12..86 step 2).map { "$it\n${time(it)} --> ${time(it + 2)}\nsubtitle $it\n" }
    return files.newFile("subs.srt").apply { writeText(cues.joinToString("\n")) }
  }

  private fun publish(video: File, subtitles: File, url: String): Process {
    val inputs = "-re -i ${video.path} -re -i ${subtitles.path} -map 0:v -map 0:a -map 1"
    return ffmpeg(*"$inputs -c copy -c:s text -f flv $url".split(' ').toTypedArray())
  }

  /** 90 s of 480p video with captions in it. */
  private fun stream(): File {
    val flv = File(files.root, "plain.flv")
    val made =
      ffmpeg(
        *"-f lavfi -i testsrc2=size=854x480:rate=30 -f lavfi -i sine=sample_rate=48000".split(' ').toTypedArray(),
        *"-c:v libx264 -preset ultrafast -bf 0 -g 60 -pix_fmt yuv420p".split(' ').toTypedArray(),
        *"-c:a aac -t 90 -f flv ${flv.path}".split(' ').toTypedArray(),
      )
    check(made.waitFor() == 0) { File(files.root, "ffmpeg.log").readText() }
    return File(files.root, "captioned.flv").apply { writeBytes(caption(flv.readBytes())) }
  }

  /** [flv] with a pair of CEA-608 bytes in each of its H.264 frames. */
  private fun caption(flv: ByteArray): ByteArray {
    val pairs = captionPairs()
    val out = java.io.ByteArrayOutputStream()
    out.write(flv, 0, 13)
    var at = 13
    var frame = 0
    while (at + 11 <= flv.size) {
      val size = ByteBuffer.wrap(flv, at, 4).int and 0xffffff
      val head = flv.copyOfRange(at, at + 11)
      var body = flv.copyOfRange(at + 11, at + 11 + size)
      // A video tag of AVC frames: five bytes, then NAL units after their lengths.
      if (head[0].toInt() == 9 && body[1].toInt() == 1) {
        val (a, b) = pairs[frame++ % pairs.size]
        val sei =
          intArrayOf(6, 4, 14, 0xb5, 0, 0x31, 0x47, 0x41, 0x39, 0x34, 3, 0x41, 0xff, 0xfc, a, b, 0xff, 0x80)
            .map { it.toByte() }
            .toByteArray()
        body = body.copyOf(5) + ByteBuffer.allocate(4).putInt(sei.size).array() + sei + body.copyOfRange(5, body.size)
      }
      ByteBuffer.wrap(head).putInt(0, (head[0].toInt() shl 24) or body.size)
      out.write(head)
      out.write(body)
      out.write(ByteBuffer.allocate(4).putInt(11 + body.size).array())
      at += 11 + size + 4
    }
    return out.toByteArray()
  }

  /** A pop-on caption, over two seconds of frames. */
  private fun captionPairs(): List<Pair<Int, Int>> {
    fun parity(b: Int) = if (Integer.bitCount(b) % 2 == 0) b or 0x80 else b
    fun control(b: Int) = List(2) { 0x14 to b }
    val text = "A CAPTION ".chunked(2) { it[0].code to it[1].code }
    val sent = control(0x20) + control(0x2e) + control(0x70) + text + control(0x2f)
    return (sent + List(60 - sent.size) { 0 to 0 }).map { (a, b) -> parity(a) to parity(b) }
  }
}
