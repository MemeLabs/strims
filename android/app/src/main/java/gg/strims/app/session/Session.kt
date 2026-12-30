// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

package gg.strims.app.session

import gg.strims.app.Phrase
import gg.strims.app.R
import gg.strims.app.node.LocalNode
import gg.strims.app.phrase
import gg.strims.app.rpc.Frontend
import gg.strims.app.rpc.RpcClient
import gg.strims.app.rpc.SIGN_IN_TIMEOUT
import gg.strims.app.ui.ProfileFormValues
import gg.strims.auth.v1.LinkedProfile
import gg.strims.auth.v1.SignInRequest
import gg.strims.auth.v1.SignUpRequest
import gg.strims.profile.v1.Profile
import java.io.File
import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update

data class SessionState(
  val linkedProfiles: List<LinkedProfile> = emptyList(),
  val loading: Boolean = false,
  val profile: Profile? = null,
  val frontend: Frontend? = null,
  val error: Phrase? = null,
  /** Whether [frontend] is of this device's node. */
  val local: Boolean = false,
)

/**
 * The signed-in profile, and those [dir] keeps to sign in with again. A profile without a server address is [node]'s.
 */
class Session(private val dir: File, private val node: LocalNode) {
  private val mutableState = MutableStateFlow(SessionState(linkedProfiles = load()))
  val state: StateFlow<SessionState> = mutableState

  suspend fun signUp(form: ProfileFormValues) =
    connect(form.serverAddress) {
      val res =
        it.auth.signUp(
          SignUpRequest(name = form.name, password = form.password, persist_login = form.persistLogin),
          SIGN_IN_TIMEOUT,
        )
      res.linked_profile to res.profile
    }

  suspend fun signIn(form: ProfileFormValues) =
    connect(form.serverAddress) {
      val password =
        SignInRequest.Password(
          name = form.name,
          password = form.password,
          persist_login = form.persistLogin,
        )
      val res = it.auth.signIn(SignInRequest(password = password), SIGN_IN_TIMEOUT)
      res.linked_profile to res.profile
    }

  /** Signs in with a profile's stored credentials; false when it has none. */
  suspend fun signIn(linked: LinkedProfile): Boolean {
    val token = linked.token?.let { SignInRequest.Token(it.profile_id, it.token, it.eol) }
    val key = linked.key?.let { SignInRequest.Key(it.profile_id, it.profile_key) }
    if (token == null && key == null) return false
    connect(linked.server_address) {
      val res = it.auth.signIn(SignInRequest(token = token, key = key), SIGN_IN_TIMEOUT)
      res.linked_profile to res.profile
    }
    return true
  }

  fun signOut() {
    state.value.frontend?.close()
    mutableState.update { SessionState(linkedProfiles = it.linkedProfiles) }
  }

  private suspend fun connect(
    address: String,
    auth: suspend (Frontend) -> Pair<LinkedProfile?, Profile?>,
  ) {
    mutableState.update { it.copy(loading = true, error = null) }
    var frontend: Frontend? = null
    try {
      frontend = Frontend(if (address.isEmpty()) node.connect() else RpcClient(address))
      val (linked, profile) = auth(frontend)
      if (linked != null) store(linked, address)
      mutableState.update {
        it.copy(loading = false, profile = profile, frontend = frontend, local = address.isEmpty())
      }
    } catch (e: Exception) {
      frontend?.close()
      if (e is CancellationException && e !is TimeoutCancellationException) throw e
      if (e !is IOException && e !is IllegalArgumentException && e !is TimeoutCancellationException) throw e
      mutableState.update { it.copy(loading = false, error = e.phrase(R.string.common_connectionFailed)) }
    }
  }

  // As the web's: a sign-in that returns no credentials keeps the stored ones.
  private fun store(linked: LinkedProfile, address: String) {
    val profiles = state.value.linkedProfiles
    val prev = profiles.find { it.name == linked.name && it.server_address == address }
    val hasCredentials =
      linked.unencrypted != null || linked.password != null || linked.token != null || linked.key != null
    if (prev != null && !hasCredentials) return
    val id = prev?.id ?: ((profiles.maxOfOrNull { it.id } ?: 0) + 1)
    val next = linked.copy(id = id, server_address = address)
    val tmp = File(dir, "$id.tmp")
    tmp.writeBytes(next.encode())
    if (!tmp.renameTo(File(dir, "$id.profile"))) throw IOException("couldn't store the profile")
    mutableState.update { s ->
      s.copy(linkedProfiles = (s.linkedProfiles.filter { it.id != id } + next).sortedBy { it.id })
    }
  }

  private fun load(): List<LinkedProfile> {
    dir.mkdirs()
    return dir
      .listFiles { f -> f.name.endsWith(".profile") }
      .orEmpty()
      .mapNotNull { runCatching { LinkedProfile.ADAPTER.decode(it.readBytes()) }.getOrNull() }
      .sortedBy { it.id }
  }
}
