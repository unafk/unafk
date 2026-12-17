package dev.unafk.terminal

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.StateListDrawable
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView
import com.termux.terminal.KeyHandler
import com.termux.terminal.TerminalColors
import com.termux.terminal.TerminalSession
import com.termux.terminal.TerminalSessionClient
import com.termux.view.TerminalView
import com.termux.view.TerminalViewClient
import java.util.Properties

/**
 * A terminal screen with a row of extra keys. Output from the server goes in
 * through [feed], keystrokes and size changes come out through [link].
 *
 * Any thread may call [feed] and [showMessage]; everything else is for the
 * main thread. [TerminalLink.write] and [TerminalLink.resize] are called on the
 * main thread and must not block.
 */
class TerminalPane(context: Context) : FrameLayout(context) {

    /** Where keystrokes and the size go. Setting it sends the current size. */
    var link: TerminalLink? = null
        set(value) {
            field = value
            if (value != null && cols > 0) value.resize(cols, rows)
        }

    /** The terminal's title (OSC 0/2), as the server sets it. */
    var onTitle: ((String) -> Unit)? = null

    /** Text size in sp. A− and A+ change it; the columns and rows follow. */
    var textSizeSp: Float = 14f
        set(value) {
            field = value.coerceIn(MIN_SP, MAX_SP)
            view.setTextSize(px(field))
        }

    private val main = Handler(Looper.getMainLooper())
    private var cols = 0
    private var rows = 0
    private var ctrl = false
    private var alt = false

    private val view = TerminalView(context, null)
    private val session: TerminalSession
    private val ctrlKey: TextView
    private val altKey: TextView

    init {
        colours
        setBackgroundColor(BG)
        session = TerminalSession(TRANSCRIPT_ROWS, SessionClient(), object : TerminalSession.Link {
            override fun write(data: ByteArray, offset: Int, count: Int) {
                link?.write(data.copyOfRange(offset, offset + count))
            }

            override fun resize(columns: Int, rows: Int) {
                cols = columns
                this@TerminalPane.rows = rows
                link?.resize(columns, rows)
            }
        })
        view.setTerminalViewClient(ViewClient())
        view.setTextSize(px(textSizeSp))
        view.isFocusable = true
        view.isFocusableInTouchMode = true
        view.setBackgroundColor(BG)
        view.attachSession(session)

        val keys = LinearLayout(context).apply {
            setBackgroundColor(BAR)
            val pad = dp(4)
            setPadding(pad, pad, pad, pad)
        }
        fun key(label: String, action: () -> Unit) = TextView(context).apply {
            text = label
            textSize = 14f
            typeface = Typeface.MONOSPACE
            gravity = Gravity.CENTER
            setTextColor(TEXT)
            minWidth = dp(44)
            setPadding(dp(8), 0, dp(8), 0)
            background = keyBackground(false)
            // The keys must never take the keyboard away from the terminal.
            isFocusable = false
            setOnClickListener { action() }
            keys.addView(this, LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, dp(40), 1f).apply {
                marginEnd = dp(4)
            })
        }
        key("Esc") { sendKey(KeyEvent.KEYCODE_ESCAPE) }
        key("Tab") { sendKey(KeyEvent.KEYCODE_TAB) }
        ctrlKey = key("Ctrl") { ctrl = !ctrl; showModifiers() }
        altKey = key("Alt") { alt = !alt; showModifiers() }
        key("←") { sendKey(KeyEvent.KEYCODE_DPAD_LEFT) }
        key("↑") { sendKey(KeyEvent.KEYCODE_DPAD_UP) }
        key("↓") { sendKey(KeyEvent.KEYCODE_DPAD_DOWN) }
        key("→") { sendKey(KeyEvent.KEYCODE_DPAD_RIGHT) }
        key("Paste") { paste() }
        key("A−") { textSizeSp -= 1f }
        key("A+") { textSizeSp += 1f }

        val column = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            addView(view, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f))
            addView(HorizontalScrollView(context).apply {
                isFillViewport = true
                isHorizontalScrollBarEnabled = false
                setBackgroundColor(BAR)
                addView(keys, LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT))
            }, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        }
        addView(column, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
    }

    /** Output from the server. Any thread; the bytes are copied. */
    fun feed(data: ByteArray) {
        if (data.isEmpty()) return
        val copy = data.copyOf()
        main.post { session.feed(copy, copy.size) }
    }

    /** A plain line in the terminal, e.g. "Connection closed." Any thread. */
    fun showMessage(text: String) {
        main.post {
            val atLineStart = session.emulator?.let { it.cursorCol == 0 } ?: true
            val line = (if (atLineStart) "" else "\r\n") + "\u001b[0m\u001b[2m" +
                text.replace("\r\n", "\n").replace("\n", "\r\n") + "\u001b[0m\r\n"
            val bytes = line.toByteArray(Charsets.UTF_8)
            session.feed(bytes, bytes.size)
        }
    }

    /** Types the clipboard's text, as a bracketed paste if the program asked for that. */
    fun paste() {
        val emulator = session.emulator ?: return
        val clip = (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).primaryClip ?: return
        val text = (0 until clip.itemCount).joinToString("") { clip.getItemAt(it).coerceToText(context)?.toString() ?: "" }
        if (text.isNotEmpty()) emulator.paste(text)
    }

    /** Focuses the terminal and shows the soft keyboard. */
    fun focusKeyboard() {
        view.requestFocus()
        view.post {
            (context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager)
                .showSoftInput(view, InputMethodManager.SHOW_IMPLICIT)
        }
    }

    private fun sendKey(keyCode: Int) {
        if (session.emulator == null) return
        var mod = 0
        if (readCtrl()) mod = mod or KeyHandler.KEYMOD_CTRL
        if (readAlt()) mod = mod or KeyHandler.KEYMOD_ALT
        // Alt+key is Esc then the key, as for typed characters.
        if (mod and KeyHandler.KEYMOD_ALT != 0 && keyCode == KeyEvent.KEYCODE_ESCAPE) session.write("\u001b")
        view.handleKeyCode(keyCode, mod)
    }

    /** Whether the sticky Ctrl is on; reading it turns it off. */
    private fun readCtrl(): Boolean {
        val on = ctrl
        if (on) { ctrl = false; showModifiers() }
        return on
    }

    private fun readAlt(): Boolean {
        val on = alt
        if (on) { alt = false; showModifiers() }
        return on
    }

    private fun showModifiers() {
        ctrlKey.background = keyBackground(ctrl)
        ctrlKey.setTextColor(if (ctrl) ACCENT else TEXT)
        altKey.background = keyBackground(alt)
        altKey.setTextColor(if (alt) ACCENT else TEXT)
    }

    private fun copy(text: String) {
        if (text.isEmpty()) return
        (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager)
            .setPrimaryClip(ClipData.newPlainText("Terminal", text))
    }

    private fun keyBackground(on: Boolean): StateListDrawable {
        fun box(fill: Int, stroke: Int) = GradientDrawable().apply {
            setColor(fill)
            cornerRadius = dp(4).toFloat()
            setStroke(dp(1), stroke)
        }
        val fill = if (on) ACCENT_DIM else SURFACE
        val stroke = if (on) ACCENT else EDGE
        return StateListDrawable().apply {
            addState(intArrayOf(android.R.attr.state_pressed), box(SURFACE2, stroke))
            addState(intArrayOf(android.R.attr.state_hovered), box(SURFACE2, stroke))
            addState(intArrayOf(), box(fill, stroke))
        }
    }

    private fun dp(v: Int): Int = (v * resources.displayMetrics.density + 0.5f).toInt()

    private fun px(sp: Float): Int =
        TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, sp, resources.displayMetrics).toInt().coerceAtLeast(1)

    private inner class SessionClient : TerminalSessionClient {
        override fun onTextChanged(changedSession: TerminalSession) = view.onScreenUpdated()
        override fun onTitleChanged(changedSession: TerminalSession) {
            onTitle?.invoke(changedSession.title ?: "")
        }
        override fun onSessionFinished(finishedSession: TerminalSession) {}
        override fun onCopyTextToClipboard(session: TerminalSession, text: String?) = copy(text ?: "")
        override fun onPasteTextFromClipboard(session: TerminalSession?) = paste()
        override fun onBell(session: TerminalSession) {}
        override fun onColorsChanged(session: TerminalSession) = view.invalidate()
        override fun onTerminalCursorStateChange(state: Boolean) {}
        override fun getTerminalCursorStyle(): Int? = null
        override fun logError(tag: String?, message: String?) { Log.e(TAG, "$tag: $message") }
        override fun logWarn(tag: String?, message: String?) { Log.w(TAG, "$tag: $message") }
        override fun logInfo(tag: String?, message: String?) { Log.i(TAG, "$tag: $message") }
        override fun logDebug(tag: String?, message: String?) { Log.d(TAG, "$tag: $message") }
        override fun logVerbose(tag: String?, message: String?) { Log.v(TAG, "$tag: $message") }
        override fun logStackTraceWithMessage(tag: String?, message: String?, e: Exception?) { Log.e(TAG, "$tag: $message", e) }
        override fun logStackTrace(tag: String?, e: Exception?) { Log.e(TAG, "$tag", e) }
    }

    private inner class ViewClient : TerminalViewClient {
        /** Pinching changes the text size a step at a time. */
        override fun onScale(scale: Float): Float {
            if (scale < 0.9f || scale > 1.1f) {
                textSizeSp += if (scale > 1f) 1f else -1f
                return 1f
            }
            return scale
        }

        override fun onSingleTapUp(e: MotionEvent) {
            if (session.emulator?.isMouseTrackingActive != true) focusKeyboard()
        }

        override fun shouldBackButtonBeMappedToEscape() = false
        override fun shouldEnforceCharBasedInput() = false
        override fun shouldUseCtrlSpaceWorkaround() = false
        override fun isTerminalViewSelected() = true
        override fun copyModeChanged(copyMode: Boolean) {}

        override fun onKeyDown(keyCode: Int, e: KeyEvent, session: TerminalSession): Boolean {
            // Ctrl+Shift+C and Ctrl+Shift+V copy and paste, as in desktop terminals.
            if (e.isCtrlPressed && e.isShiftPressed) {
                when (keyCode) {
                    KeyEvent.KEYCODE_V -> { paste(); return true }
                    KeyEvent.KEYCODE_C -> {
                        if (view.isSelectingText) {
                            copy(view.selectedText ?: "")
                            view.stopTextSelectionMode()
                        }
                        return true
                    }
                }
            }
            return false
        }

        override fun onKeyUp(keyCode: Int, e: KeyEvent) = false
        override fun onLongPress(event: MotionEvent) = false
        override fun readControlKey() = readCtrl()
        override fun readAltKey() = readAlt()
        override fun readShiftKey() = false
        override fun readFnKey() = false
        override fun onCodePoint(codePoint: Int, ctrlDown: Boolean, session: TerminalSession) = false
        override fun onEmulatorSet() {}
        override fun logError(tag: String?, message: String?) { Log.e(TAG, "$tag: $message") }
        override fun logWarn(tag: String?, message: String?) { Log.w(TAG, "$tag: $message") }
        override fun logInfo(tag: String?, message: String?) { Log.i(TAG, "$tag: $message") }
        override fun logDebug(tag: String?, message: String?) { Log.d(TAG, "$tag: $message") }
        override fun logVerbose(tag: String?, message: String?) { Log.v(TAG, "$tag: $message") }
        override fun logStackTraceWithMessage(tag: String?, message: String?, e: Exception?) { Log.e(TAG, "$tag: $message", e) }
        override fun logStackTrace(tag: String?, e: Exception?) { Log.e(TAG, "$tag", e) }
    }

    private companion object {
        const val TAG = "unafk"
        const val TRANSCRIPT_ROWS = 5000
        const val MIN_SP = 6f
        const val MAX_SP = 40f

        // The apps' look (shared Ui): near-black, warm white, orange accent.
        const val BG = 0xFF121212.toInt()
        const val BAR = 0xFF1C1C1C.toInt()
        const val SURFACE = 0xFF1C1C1C.toInt()
        const val SURFACE2 = 0xFF272727.toInt()
        const val EDGE = 0xFF3A3A38.toInt()
        const val TEXT = 0xFFEDEDEA.toInt()
        const val ACCENT = 0xFFFF5C1A.toInt()
        const val ACCENT_DIM = 0x33FF5C1A

        /** The default colours of every terminal: ours instead of Termux's black and white. */
        val colours: Unit by lazy {
            TerminalColors.COLOR_SCHEME.updateWith(Properties().apply {
                setProperty("background", "#121212")
                setProperty("foreground", "#ededea")
                setProperty("cursor", "#ff5c1a")
            })
        }
    }
}
