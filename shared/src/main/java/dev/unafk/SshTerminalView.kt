package dev.unafk

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.text.InputType
import android.util.Log
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView
import dev.unafk.terminal.TerminalPane
import kotlin.concurrent.thread

/**
 * A terminal on one computer: a title bar saying what is going on, a card
 * that asks for what the connection needs (user name, password, trusting a
 * changed key), and the terminal itself. The terminal window fills itself with
 * it; the headset workspace puts it on a panel.
 *
 * Call [start] once it is shown and [destroy] when it goes away.
 */
class SshTerminalView(
    context: Context,
    val computerName: String,
    val ip: String,
    /** When set, the title bar has a Close button that calls it. */
    private val onClose: (() -> Unit)? = null,
) : LinearLayout(context) {
    val pane = TerminalPane(context)
    private val title = Ui.text(context, computerName, 16f, Ui.TEXT, 500)
    private val stateLine = Ui.label(context, "", 12f, Ui.MUTED, caps = false)
    private val reconnect = action("Reconnect") { session.connect(session.user) }
    private val card = LinearLayout(context).apply {
        orientation = VERTICAL
        visibility = GONE
        background = Ui.box(context, Ui.SURFACE, Ui.LINE)
        setPadding(dp(16), dp(14), dp(16), dp(14))
    }
    private val session = SshSession(context, computerName, ip, pane) { onState(it) }
    private var termTitle = ""
    private var showingKey = false

    init {
        orientation = VERTICAL
        setBackgroundColor(Ui.BG)
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(16), dp(8), dp(8), dp(8))
            addView(LinearLayout(context).apply {
                orientation = VERTICAL
                addView(title.apply { maxLines = 1 })
                addView(stateLine.apply { maxLines = 2 }, LayoutParams(Ui.WRAP, Ui.WRAP).apply { topMargin = dp(3) })
            }, LayoutParams(0, Ui.WRAP, 1f))
            addView(reconnect.apply { visibility = GONE }, actionLp())
            addView(action("Public key") { showKey() }, actionLp())
            if (onClose != null) addView(action("Close") { onClose.invoke() }, actionLp())
        })
        addView(Ui.divider(context))
        addView(card, LayoutParams(Ui.MATCH, Ui.WRAP).apply { setMargins(dp(12), dp(12), dp(12), 0) })
        addView(pane, LayoutParams(Ui.MATCH, 0, 1f))
        pane.onTitle = { t -> post { termTitle = t; if (session.state is SshSession.State.Open) showOpen() } }
    }

    /** Asks for the user name the first time, otherwise connects with the one used last. */
    fun start() {
        val user = SshSession.lastUser(context, computerName)
        if (user.isEmpty()) askUser("") else session.connect(user)
    }

    fun destroy() = session.destroy()

    // ---- what is shown ---------------------------------------------------------

    private fun onState(s: SshSession.State) {
        reconnect.visibility = GONE
        if (!showingKey) hideCard()
        when (s) {
            is SshSession.State.Connecting -> say("Connecting…")
            is SshSession.State.SignIn -> {
                say("Sign in with Tailscale: open the link below")
                askSignIn(s.url)
            }
            is SshSession.State.Open -> {
                showOpen()
                if (!showingKey) pane.focusKeyboard()
            }
            is SshSession.State.NeedsPassword -> {
                say("Password for ${session.user}@$computerName")
                askPassword()
            }
            is SshSession.State.HostKeyChanged -> {
                say("The computer's key has changed", Ui.WARN)
                askTrust(s.fingerprint)
            }
            is SshSession.State.Failed -> {
                say("Couldn't connect: ${s.reason}", Ui.ERR)
                pane.showMessage("Couldn't connect: ${s.reason}")
                reconnect.visibility = VISIBLE
                if (!showingKey) offerOtherUser()
            }
            is SshSession.State.Closed -> {
                say("Connection closed")
                pane.showMessage("Connection closed.")
                reconnect.visibility = VISIBLE
            }
        }
    }

    private fun showOpen() = say(termTitle.ifEmpty { "${session.user}@$computerName" }, Ui.OK)

    private fun say(text: String, color: Int = Ui.MUTED) {
        stateLine.text = text
        stateLine.setTextColor(color)
    }

    private fun hideCard() {
        card.removeAllViews()
        card.visibility = GONE
    }

    private fun showCard(vararg views: View) {
        card.removeAllViews()
        for ((i, v) in views.withIndex()) card.addView(v, LayoutParams(Ui.MATCH, Ui.WRAP).apply { if (i > 0) topMargin = dp(10) })
        card.visibility = VISIBLE
    }

    private fun askUser(prefill: String) {
        say("User name on $computerName")
        val field = field(prefill, password = false)
        val go = { field.text.toString().trim().takeIf { it.isNotEmpty() }?.let { hideCard(); hideKeyboard(field); session.connect(it) } }
        showCard(
            Ui.text(context, "Which user do you sign in as on $computerName?", 14f, Ui.TEXT),
            field,
            buttons(primary("Connect") { go() }),
        )
        submitOnEnter(field) { go() }
        focus(field)
    }

    private fun askPassword() {
        val field = field("", password = true)
        val go = {
            val pw = field.text.toString()
            field.setText("")
            hideCard()
            hideKeyboard(field)
            session.connect(session.user, pw)
        }
        showCard(
            Ui.text(context, "Password for ${session.user}@$computerName", 14f, Ui.TEXT),
            Ui.label(context, "It is not stored. To skip it next time, add this device's public key to the computer.", 12f, Ui.MUTED, caps = false).apply { setLineSpacing(0f, 1.25f) },
            field,
            buttons(primary("Connect") { go() }, secondary("Other user") { askUser(session.user) }, secondary("Public key") { showKey() }),
        )
        submitOnEnter(field) { go() }
        focus(field)
    }

    private fun askTrust(fingerprint: String) {
        showCard(
            Ui.text(context, "The computer's key has changed", 14f, Ui.WARN, 500),
            Ui.label(
                context,
                "$computerName answered with a different key than last time. That happens when it was set up again, " +
                    "but it can also mean someone is in between. Trust the new key only if you know why it changed.\n\n$fingerprint",
                12f, Ui.MUTED, caps = false,
            ).apply { setLineSpacing(0f, 1.25f); setTextIsSelectable(true) },
            buttons(primary("Trust new key") { hideCard(); session.trustNewKey() }, secondary("Cancel") { hideCard(); session.stop(); say("Not connected"); reconnect.visibility = VISIBLE }),
        )
    }

    private fun askSignIn(url: String) {
        showCard(
            Ui.text(context, "Sign in with Tailscale", 14f, Ui.TEXT, 500),
            Ui.label(context, "The computer asks you to confirm it's you. Open the link, sign in, and the terminal goes on by itself.", 12f, Ui.MUTED, caps = false).apply { setLineSpacing(0f, 1.25f) },
            Ui.label(context, url, 12f, Ui.TEXT, caps = false).apply { setTextIsSelectable(true) },
            buttons(primary("Open link") {
                runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
            }, secondary("Copy link") { copy("Sign-in link", url) }),
        )
    }

    private fun offerOtherUser() {
        showCard(
            Ui.label(context, "Signed in as ${session.user}. If that is the wrong user, pick another.", 12f, Ui.MUTED, caps = false),
            buttons(secondary("Other user") { askUser(session.user) }, secondary("Public key") { showKey() }),
        )
    }

    /** This device's public key, to add to the computer's authorized_keys. */
    private fun showKey() {
        showingKey = true
        val keyText = Ui.label(context, "Making a key…", 12f, Ui.TEXT, caps = false).apply { setTextIsSelectable(true) }
        val done = { showingKey = false; hideCard(); onState(session.state) }
        showCard(
            Ui.text(context, "This device's public key", 14f, Ui.TEXT, 500),
            Ui.label(
                context,
                "To sign in without a password, add this line to ~/.ssh/authorized_keys on $computerName (in the home folder of the user you sign in as).",
                12f, Ui.MUTED, caps = false,
            ).apply { setLineSpacing(0f, 1.25f) },
            keyText,
            buttons(primary("Copy") { copy("Public key", keyText.text.toString()) }, secondary("Done") { done() }),
        )
        thread(name = "ssh-pubkey") {
            val line = runCatching { SshKeys.publicKeyLine(context) }
                .onFailure { Log.w("unafk", "ssh: public key", it) }
                .getOrElse { "Couldn't make a key: ${it.message}" }
            post { keyText.text = line }
        }
    }

    // ---- small parts ------------------------------------------------------------

    private fun copy(label: String, text: String) {
        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        cm.setPrimaryClip(ClipData.newPlainText(label, text))
    }

    private fun field(prefill: String, password: Boolean) = EditText(context).apply {
        setText(prefill)
        setSelection(text.length)
        isSingleLine = true
        textSize = 15f
        setTextColor(Ui.TEXT)
        setHintTextColor(Ui.FAINT)
        hint = if (password) "Password" else "User name"
        typeface = Ui.mono(context)
        background = Ui.box(context, Ui.SURFACE2, Ui.EDGE)
        setPadding(dp(12), dp(10), dp(12), dp(10))
        inputType = if (password) InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
        else InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
        imeOptions = EditorInfo.IME_ACTION_GO
    }

    private fun submitOnEnter(field: EditText, go: () -> Unit) {
        field.setOnEditorActionListener { _, action, ev ->
            if (action == EditorInfo.IME_ACTION_GO || (ev?.keyCode == KeyEvent.KEYCODE_ENTER && ev.action == KeyEvent.ACTION_DOWN)) { go(); true } else false
        }
    }

    private fun focus(field: EditText) {
        field.requestFocus()
        field.post {
            (context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager).showSoftInput(field, InputMethodManager.SHOW_IMPLICIT)
        }
    }

    private fun hideKeyboard(field: EditText) {
        (context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager).hideSoftInputFromWindow(field.windowToken, 0)
    }

    private fun buttons(vararg b: TextView) = LinearLayout(context).apply {
        gravity = Gravity.CENTER_VERTICAL
        for ((i, v) in b.withIndex()) addView(v, LayoutParams(Ui.WRAP, dp(38)).apply { if (i > 0) marginStart = dp(8) })
    }

    private fun primary(text: String, onClick: () -> Unit) = Ui.text(context, text, 14f, Ui.INK, 600).apply {
        gravity = Gravity.CENTER
        setPadding(dp(16), 0, dp(16), 0)
        background = Ui.pressable(context, Ui.ACCENT, 0xFFFF7A45.toInt())
        isClickable = true
        setOnClickListener { onClick() }
    }

    private fun secondary(text: String, onClick: () -> Unit) = Ui.text(context, text, 14f, Ui.TEXT, 500).apply {
        gravity = Gravity.CENTER
        setPadding(dp(14), 0, dp(14), 0)
        background = Ui.pressable(context, 0, Ui.SURFACE2, Ui.EDGE)
        isClickable = true
        setOnClickListener { onClick() }
    }

    private fun action(text: String, onClick: () -> Unit) = Ui.label(context, text, 12f, Ui.TEXT, bold = true).apply {
        gravity = Gravity.CENTER
        setPadding(dp(10), 0, dp(10), 0)
        background = Ui.pressable(context, 0, Ui.SURFACE2, Ui.EDGE)
        isClickable = true
        setOnClickListener { onClick() }
    }

    private fun actionLp() = LayoutParams(Ui.WRAP, dp(32)).apply { marginStart = dp(8) }

    private fun dp(v: Int) = Ui.dp(context, v)
}
