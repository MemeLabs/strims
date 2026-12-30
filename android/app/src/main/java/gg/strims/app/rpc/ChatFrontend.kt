// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.rpc

import com.squareup.wire.Message
import com.squareup.wire.ProtoAdapter
import gg.strims.network.v1.directory.FrontendGetUsersRequest
import gg.strims.network.v1.directory.FrontendGetUsersResponse
import gg.strims.network.v1.directory.FrontendWatchListingUsersRequest
import gg.strims.network.v1.directory.FrontendWatchListingUsersResponse
import gg.strims.ppspp.proto.ClientMuteRequest
import gg.strims.ppspp.proto.ClientMuteResponse
import gg.strims.ppspp.proto.ClientSendMessageRequest
import gg.strims.ppspp.proto.ClientSendMessageResponse
import gg.strims.ppspp.proto.ClientUnmuteRequest
import gg.strims.ppspp.proto.ClientUnmuteResponse
import gg.strims.ppspp.proto.DeleteWhisperThreadRequest
import gg.strims.ppspp.proto.DeleteWhisperThreadResponse
import gg.strims.ppspp.proto.HighlightRequest
import gg.strims.ppspp.proto.HighlightResponse
import gg.strims.ppspp.proto.IgnoreRequest
import gg.strims.ppspp.proto.IgnoreResponse
import gg.strims.ppspp.proto.ListWhispersRequest
import gg.strims.ppspp.proto.ListWhispersResponse
import gg.strims.ppspp.proto.MarkWhispersReadRequest
import gg.strims.ppspp.proto.MarkWhispersReadResponse
import gg.strims.ppspp.proto.OpenClientRequest
import gg.strims.ppspp.proto.OpenClientResponse
import gg.strims.ppspp.proto.SetUIConfigRequest
import gg.strims.ppspp.proto.SetUIConfigResponse
import gg.strims.ppspp.proto.TagRequest
import gg.strims.ppspp.proto.TagResponse
import gg.strims.ppspp.proto.UnhighlightRequest
import gg.strims.ppspp.proto.UnhighlightResponse
import gg.strims.ppspp.proto.UnignoreRequest
import gg.strims.ppspp.proto.UnignoreResponse
import gg.strims.ppspp.proto.UntagRequest
import gg.strims.ppspp.proto.UntagResponse
import gg.strims.ppspp.proto.WatchUIConfigRequest
import gg.strims.ppspp.proto.WatchUIConfigResponse
import gg.strims.ppspp.proto.WatchWhispersRequest
import gg.strims.ppspp.proto.WatchWhispersResponse
import gg.strims.ppspp.proto.WhisperRequest
import gg.strims.ppspp.proto.WhisperResponse
import kotlinx.coroutines.flow.Flow

private const val DIRECTORY = "strims.network.v1.directory.DirectoryFrontend"

/** The frontend API's chat methods, and the directory's of people. */
class ChatFrontend(private val rpc: RpcClient) {
  private suspend fun <T : Message<T, *>> call(name: String, req: Message<*, *>, res: ProtoAdapter<T>): T =
    rpc.unary("strims.chat.v1.ChatFrontend.$name", req, res)

  private fun <T : Message<T, *>> watch(name: String, req: Message<*, *>, res: ProtoAdapter<T>): Flow<T> =
    rpc.stream("strims.chat.v1.ChatFrontend.$name", req, res)

  fun openClient(req: OpenClientRequest) = watch("OpenClient", req, OpenClientResponse.ADAPTER)

  suspend fun sendMessage(req: ClientSendMessageRequest) =
    call("ClientSendMessage", req, ClientSendMessageResponse.ADAPTER)

  suspend fun mute(req: ClientMuteRequest) = call("ClientMute", req, ClientMuteResponse.ADAPTER)

  suspend fun unmute(req: ClientUnmuteRequest) = call("ClientUnmute", req, ClientUnmuteResponse.ADAPTER)

  fun watchWhispers() = watch("WatchWhispers", WatchWhispersRequest(), WatchWhispersResponse.ADAPTER)

  suspend fun listWhispers(req: ListWhispersRequest) =
    call("ListWhispers", req, ListWhispersResponse.ADAPTER)

  suspend fun whisper(req: WhisperRequest) = call("Whisper", req, WhisperResponse.ADAPTER)

  suspend fun markWhispersRead(req: MarkWhispersReadRequest) =
    call("MarkWhispersRead", req, MarkWhispersReadResponse.ADAPTER)

  suspend fun deleteWhisperThread(req: DeleteWhisperThreadRequest) =
    call("DeleteWhisperThread", req, DeleteWhisperThreadResponse.ADAPTER)

  fun watchUIConfig() = watch("WatchUIConfig", WatchUIConfigRequest(), WatchUIConfigResponse.ADAPTER)

  suspend fun setUIConfig(req: SetUIConfigRequest) =
    call("SetUIConfig", req, SetUIConfigResponse.ADAPTER)

  suspend fun ignore(req: IgnoreRequest) = call("Ignore", req, IgnoreResponse.ADAPTER)

  suspend fun unignore(req: UnignoreRequest) = call("Unignore", req, UnignoreResponse.ADAPTER)

  suspend fun highlight(req: HighlightRequest) = call("Highlight", req, HighlightResponse.ADAPTER)

  suspend fun unhighlight(req: UnhighlightRequest) =
    call("Unhighlight", req, UnhighlightResponse.ADAPTER)

  suspend fun tag(req: TagRequest) = call("Tag", req, TagResponse.ADAPTER)

  suspend fun untag(req: UntagRequest) = call("Untag", req, UntagResponse.ADAPTER)

  suspend fun getUsers(): FrontendGetUsersResponse =
    rpc.unary("$DIRECTORY.GetUsers", FrontendGetUsersRequest(), FrontendGetUsersResponse.ADAPTER)

  fun watchListingUsers(req: FrontendWatchListingUsersRequest): Flow<FrontendWatchListingUsersResponse> =
    rpc.stream("$DIRECTORY.WatchListingUsers", req, FrontendWatchListingUsersResponse.ADAPTER)
}
