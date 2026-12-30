// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.rpc

import gg.strims.auth.v1.AuthFrontendClient
import gg.strims.autoseed.v1.AutoseedFrontendClient
import gg.strims.debug.v1.DebugClient
import gg.strims.network.v1.NetworkFrontendClient
import gg.strims.network.v1.bootstrap.BootstrapFrontendClient
import gg.strims.network.v1.directory.DirectoryFrontendClient
import gg.strims.ppspp.proto.ChatFrontendClient
import gg.strims.ppspp.proto.ChatServerFrontendClient
import gg.strims.notification.v1.NotificationFrontendClient
import gg.strims.profile.v1.ProfileFrontendClient
import gg.strims.replication.v1.ReplicationFrontendClient
import gg.strims.video.v1.EgressClient
import gg.strims.video.v1.HLSEgressClient
import gg.strims.video.v1.VideoChannelFrontendClient
import gg.strims.video.v1.VideoIngressClient
import gg.strims.vnic.v1.VNICFrontendClient
import gg.strims.vnic.v1.WebRTCFrontendClient
import java.io.IOException
import kotlin.time.Duration.Companion.seconds

/** The node's frontend API, by service. */
class Frontend(rpc: RpcClient) : AutoCloseable by rpc {
  val auth = AuthFrontendClient(rpc)
  val autoseed = AutoseedFrontendClient(rpc)
  val bootstrap = BootstrapFrontendClient(rpc)
  val chat = ChatFrontendClient(rpc)
  val chatServers = ChatServerFrontendClient(rpc)
  val debug = DebugClient(rpc)
  val directory = DirectoryFrontendClient(rpc)
  val egress = EgressClient(rpc)
  val hlsEgress = HLSEgressClient(rpc)
  val networks = NetworkFrontendClient(rpc)
  val notifications = NotificationFrontendClient(rpc)
  val profile = ProfileFrontendClient(rpc)
  val replication = ReplicationFrontendClient(rpc)
  val videoChannels = VideoChannelFrontendClient(rpc)
  val videoIngress = VideoIngressClient(rpc)
  val vnic = VNICFrontendClient(rpc)
  val webRtc = WebRTCFrontendClient(rpc)
}

/** Deriving a password's key takes longer than most calls. */
val SIGN_IN_TIMEOUT = 60.seconds

/** A field every answer has. */
fun <T : Any> T?.required(): T = this ?: throw IOException("the node's answer is incomplete")
