package dev.unafk

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Log
import dev.unafk.terminal.TerminalLink
import dev.unafk.terminal.TerminalPane
import tsbridge.Tsbridge
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import kotlin.concurrent.thread

/**
 * One SSH connection to a computer, shown in a [TerminalPane]: output from the
 * bridge goes into the pane, keystrokes and size changes go back. Used by the
 * terminal window and the workspace's terminal panels; they show [State] in
 * their own way and ask for what it needs (a user name, a password).
 *
 * A reader thread loops on `sshRead`; writes go through one writer thread so
 * they stay in order. [connect] again (with a password, or after the key was
 * trusted) replaces the connection.
 */
class SshSession(
    private val context: Context,
    val name: String,
    val ip: String,
    private val pane: TerminalPane,
    /** Called on the main thread whenever the state changes. */
    private val onState: (State) -> Unit,
) : TerminalLink {
    sealed class State {
        object Connecting : State()
        /** Tailscale SSH wants the user to sign in at [url] first ("check" mode). */
        class SignIn(val url: String) : State()
        object Open : State()
        object NeedsPassword : State()
        class HostKeyChanged(val fingerprint: String) : State()
        class Failed(val reason: String) : State()
        object Closed : State()
    }

    var state: State = State.Closed
        private set
    var user: String = ""
        private set

    private val ui = Handler(Looper.getMainLooper())
    private val writer: ExecutorService = Executors.newSingleThreadExecutor { Thread(it, "ssh-write-$name") }
    @Volatile private var id = 0L
    @Volatile private var cols = 80
    @Volatile private var rows = 24
    @Volatile private var destroyed = false

    init {
        pane.link = this
    }

    /** Connects as [user], trying Tailscale SSH, this device's key and then [password] if given. */
    fun connect(user: String, password: String = "") {
        if (destroyed) return
        this.user = user
        rememberUser(context, name, user)
        stop()
        set(State.Connecting)
        thread(name = "ssh-connect-$name") {
            val key = runCatching { SshKeys.privateKey(context) }
                .onFailure { Log.w(TAG, "ssh: no device key", it) }
                .getOrDefault(ByteArray(0))
            val sid = try {
                Tsbridge.sshConnect(ip, SSH_PORT, user, key, password, cols.toLong(), rows.toLong())
            } finally {
                key.fill(0) // the bridge keeps its own copy for the connection
            }
            if (destroyed) { Tsbridge.sshClose(sid); return@thread }
            id = sid
            watch(sid)
            read(sid)
        }
    }

    /** Forgets the computer's remembered key, so the next connection trusts the one it now offers. */
    fun trustNewKey() {
        thread(name = "ssh-forget-$name") {
            runCatching { Tsbridge.sshForgetHostKey(ip) }.onFailure { Log.w(TAG, "ssh: forget host key", it) }
            ui.post { connect(user) }
        }
    }

    /** Ends the connection; the pane stays as it is. */
    fun stop() {
        val sid = id
        id = 0L
        if (sid != 0L) writer.execute { Tsbridge.sshClose(sid) }
    }

    /** Ends the connection for good, when the window or panel goes away. */
    fun destroy() {
        destroyed = true
        stop()
        writer.shutdown()
        if (pane.link === this) pane.link = null
    }

    override fun write(data: ByteArray) {
        val sid = id
        if (sid == 0L || destroyed) return
        writer.execute { runCatching { Tsbridge.sshWrite(sid, data) } }
    }

    override fun resize(cols: Int, rows: Int) {
        this.cols = cols
        this.rows = rows
        val sid = id
        if (sid == 0L || destroyed) return
        writer.execute { runCatching { Tsbridge.sshResize(sid, cols.toLong(), rows.toLong()) } }
    }

    // ---- threads -------------------------------------------------------------

    /** Output into the pane until the session is over, then the final state. */
    private fun read(sid: Long) {
        var signIn: String? = null
        while (true) {
            val data = try { Tsbridge.sshRead(sid) } catch (e: Exception) { break } ?: break
            if (id != sid) break
            pane.feed(data)
            // Tailscale SSH's "check" mode prints a sign-in link before the shell starts.
            if (signIn == null && state !is State.Open) {
                LINK.find(String(data, Charsets.UTF_8))?.let { m ->
                    signIn = m.value
                    post(sid, State.SignIn(m.value))
                }
            }
        }
        if (id != sid) return
        post(sid, parse(Tsbridge.sshState(sid)).let { if (it is State.Connecting || it is State.Open) State.Closed else it })
        Tsbridge.sshClose(sid)
        if (id == sid) id = 0L
    }

    /** The state as it moves from connecting to open; the reader reports the end. */
    private fun watch(sid: Long) = thread(name = "ssh-state-$name") {
        while (id == sid && !destroyed) {
            val s = parse(Tsbridge.sshState(sid))
            if (s is State.Open) { post(sid, s); return@thread }
            if (s !is State.Connecting) return@thread
            Thread.sleep(250)
        }
    }

    private fun post(sid: Long, s: State) = ui.post {
        if (id != sid && !(s.isEnd && id == 0L)) return@post
        if (destroyed) return@post
        // While Tailscale's sign-in is waiting, "connecting" is not news.
        if (s is State.Connecting && state is State.SignIn) return@post
        state = s
        onState(s)
    }

    private fun set(s: State) {
        state = s
        onState(s)
    }

    private val State.isEnd: Boolean get() = this !is State.Connecting && this !is State.Open && this !is State.SignIn

    companion object {
        private const val TAG = "unafk"
        const val SSH_PORT = 22L
        private val LINK = Regex("https://login\\.tailscale\\.com/\\S+|https://\\S*tailscale\\S*/\\S+")

        fun parse(s: String): State = when {
            s == "connecting" -> State.Connecting
            s == "open" -> State.Open
            s == "needs-password" -> State.NeedsPassword
            s.startsWith("host-key-changed") -> State.HostKeyChanged(s.removePrefix("host-key-changed").trim())
            s.startsWith("failed") -> State.Failed(s.removePrefix("failed").trim().ifEmpty { "Couldn't connect." })
            else -> State.Closed
        }

        private fun prefs(c: Context) = c.getSharedPreferences("ssh", Context.MODE_PRIVATE)

        /** The user name last used on [computer], or "" the first time. */
        fun lastUser(c: Context, computer: String): String = prefs(c).getString("user:$computer", "") ?: ""

        fun rememberUser(c: Context, computer: String, user: String) {
            prefs(c).edit().putString("user:$computer", user).apply()
        }
    }
}
