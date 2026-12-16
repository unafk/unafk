package dev.unafk

import android.app.Activity
import android.os.Bundle
import android.view.WindowInsets

/**
 * A terminal on one computer in its own window: on the phone, and as a 2D
 * window on the headset. Extras: [EXTRA_NAME], [EXTRA_IP].
 *
 * Keys go to the terminal as they are: the phone's Ctrl/⌘ swap belongs to the
 * remote screen (its StreamActivity) and does not apply here.
 */
class TerminalActivity : Activity() {
    private var view: SshTerminalView? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val name = intent.getStringExtra(EXTRA_NAME) ?: ""
        val ip = intent.getStringExtra(EXTRA_IP) ?: run { finish(); return }
        title = name.ifEmpty { ip }
        val v = SshTerminalView(this, name.ifEmpty { ip }, ip)
        // Edge to edge (target SDK 35): keep clear of the status bar, camera cutout,
        // gesture bar and the on-screen keyboard.
        v.setOnApplyWindowInsetsListener { w, insets ->
            val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
            w.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            WindowInsets.CONSUMED
        }
        view = v
        setContentView(v)
        v.start()
    }

    override fun onDestroy() {
        view?.destroy()
        view = null
        super.onDestroy()
    }

    companion object {
        const val EXTRA_NAME = "name"
        const val EXTRA_IP = "ip"
    }
}
