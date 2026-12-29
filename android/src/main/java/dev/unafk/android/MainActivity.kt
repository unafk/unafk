package dev.unafk.android

import android.content.Intent
import android.app.ActivityOptions
import android.os.Bundle
import android.util.Log
import android.view.Display
import dev.unafk.DevicesActivity

/** The phone's list of computers: choosing one opens it full screen. */
class MainActivity : DevicesActivity() {
    override val fallbackName: String get() = "android"
    override val deviceWord: String get() = "phone"
    override val updateName: String get() = "android"
    override val looksForUpdates: Boolean get() = true

    private companion object { const val EXTRA_MOVED = "moved" }

    /**
     * Opened on an attached monitor (desktop mode): move to the phone's own
     * screen. The list and the controls stay on the phone, and the monitor is
     * left free for the computer's picture.
     */
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val here = display?.displayId ?: Display.DEFAULT_DISPLAY
        if (here == Display.DEFAULT_DISPLAY || intent.getBooleanExtra(EXTRA_MOVED, false)) return
        runCatching {
            startActivity(
                Intent(this, MainActivity::class.java)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
                    .putExtra(EXTRA_MOVED, true),
                ActivityOptions.makeBasic().setLaunchDisplayId(Display.DEFAULT_DISPLAY).toBundle(),
            )
            Log.i("unafk", "opened on display $here, moved to the phone's screen")
            finish()
        }.onFailure { Log.w("unafk", "could not move to the phone's screen: $it") }
    }

    override fun openDevice(name: String, ip: String, online: List<Pair<String, String>>) {
        val known = online.map { computer(it.second) }
        startActivity(
            Intent(this, StreamActivity::class.java)
                .putExtra(StreamActivity.EXTRA_NAMES, online.map { it.first }.toTypedArray())
                .putExtra(StreamActivity.EXTRA_IPS, online.map { it.second }.toTypedArray())
                .putExtra(StreamActivity.EXTRA_OS, known.map { it?.os ?: "" }.toTypedArray())
                .putExtra(StreamActivity.EXTRA_PATHS, known.map { it?.path ?: "" }.toTypedArray())
                .putExtra(StreamActivity.EXTRA_SCREENS, known.map { it?.screens ?: 0 }.toIntArray())
                .putExtra(StreamActivity.EXTRA_INDEX, online.indexOfFirst { it.second == ip }.coerceAtLeast(0))
        )
    }
}
