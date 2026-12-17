package dev.unafk

import android.media.MediaCodec
import android.media.MediaFormat
import android.util.Log
import android.view.Surface
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.Socket
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

/**
 * One of a host's screens as a stream: a connection that carries its video
 * one way and pointer and key input the other, decoded straight onto a
 * [Surface]. Where that surface is shown (a tile in a window, a panel in the
 * 3D workspace) is the owner's business.
 *
 * Between [start] and [stop] the stream keeps itself alive: a dropped
 * connection is retried every two seconds.
 */
class ScreenStream(
    val displayId: Long,
    /** Loopback port that reaches the host, or 0 while there is none yet. */
    private val port: () -> Int,
    private val requestHeight: () -> Int,
    private val requestKbps: () -> Int,
) {
    /** Called with the picture size once the host has answered. Any thread. */
    var onSize: (width: Int, height: Int) -> Unit = { _, _ -> }
    /** Called with a message for the user, or null to clear it. Any thread. */
    var onStatus: (String?) -> Unit = {}
    /** Called when the host says this screen no longer exists. Any thread. */
    var onGone: () -> Unit = {}
    /** False asks the host to leave its pointer out of the picture, for a viewer that shows its own. */
    @Volatile var showCursor = true
    /** Whether the host's pointer is in the picture; true for a host too old to leave it out. */
    @Volatile var pointerInPicture = true
        private set
    /** False while the host cannot record its screen and sends a test pattern instead. */
    @Volatile var screenOk = true
        private set
    /** Why the host sends a test pattern instead of the screen, in words to show; null if it did not say. */
    @Volatile var screenWhy: String? = null
        private set
    /** False while the host may not control its computer: the picture works, mouse and keyboard do nothing. */
    @Volatile var controlOk = true
        private set
    /** Called each time the connection is lost and is about to be tried again. Any thread. */
    var onDropped: () -> Unit = {}
    /** Called when someone at the computer ended the session there. The stream does not reconnect. Any thread. */
    var onEnded: () -> Unit = {}
    /** Called after every 150th frame shown; a hook for debug snapshots. */
    var onFrames: (shown: Long) -> Unit = {}

    @Volatile private var running = false
    @Volatile private var socket: Socket? = null
    @Volatile private var generation = 0 // bumped whenever streaming should (re)start or stop
    @Volatile var connected = false
        private set
    private val outbox = LinkedBlockingQueue<String>()
    var videoW = 16
        private set
    var videoH = 9
        private set

    // Counters for the periodic stats line; written by one thread each.
    @Volatile private var bytesIn = 0L
    @Volatile private var unitsIn = 0L

    fun start(surface: Surface) {
        val mine = ++generation
        thread(name = "stream-$displayId") {
            var attempt = 0
            while (generation == mine) {
                val p = port()
                if (p == 0) { // the owner has not reached the host yet
                    Thread.sleep(300)
                    continue
                }
                running = true
                thread(name = "input-$displayId") { sendLoop() }
                val gone = session(p, surface, quiet = attempt > 0)
                connected = false
                if (generation != mine) break
                if (ended) {
                    onEnded()
                    break
                }
                if (gone) {
                    onGone()
                    break
                }
                attempt++
                onDropped()
                say("Reconnecting…")
                Thread.sleep(2000)
            }
        }
    }

    fun stop() {
        generation++
        running = false
        runCatching { socket?.close() }
    }

    private fun say(text: String?) = onStatus(text)

    @Volatile private var ended = false

    /** Runs one connection until it ends. Returns true if the host says this screen is gone. */
    private fun session(port: Int, surface: Surface, quiet: Boolean): Boolean {
        var codec: MediaCodec? = null
        try {
            if (!quiet) say("Connecting…")
            val sock = Socket("127.0.0.1", port).apply { tcpNoDelay = true }
            socket = sock
            val hello = """{"h":${requestHeight()},"fps":$REQUEST_FPS,"kbps":${requestKbps()},"display":$displayId${if (showCursor) "" else ",\"cursor\":false"}}"""
            sock.getOutputStream().write((hello + "\n").toByteArray())
            val input = sock.getInputStream()
            val header = JSONObject(readLine(input))
            // An older app treats this like a screen that is gone and connects again.
            if (header.optBoolean("ended")) { ended = true; return false }
            if (header.has("error")) return true
            videoW = header.getInt("w")
            videoH = header.getInt("h")
            pointerInPicture = !header.optBoolean("nopointer")
            screenOk = header.optBoolean("screen")
            screenWhy = header.optString("why").ifBlank { null }
            controlOk = header.optBoolean("control")
            Log.i(TAG, "stream header: $header")
            onSize(videoW, videoH)
            say(
                when {
                    !header.optBoolean("screen") ->
                        "Showing a test pattern: " + (screenWhy ?: NO_SCREEN_OLD_HOST)
                    !header.optBoolean("control") ->
                        "View only: allow Accessibility for unafk-host on that Mac to control it."
                    else -> null
                }
            )

            val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, videoW, videoH).apply {
                setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
                setInteger(MediaFormat.KEY_PRIORITY, 0)
                // Qualcomm's decoder (Quest) otherwise holds frames back for reordering.
                setInteger("vendor.qti-ext-dec-low-latency.enable", 1)
                setInteger("vendor.qti-ext-dec-picture-order.enable", 1)
            }
            codec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
            codec.configure(format, surface, null, 0)
            codec.start()
            connected = true
            thread(name = "render-$displayId") { renderLoop(codec) }
            decodeLoop(input, codec)
        } catch (e: Exception) {
            if (running) Log.w(TAG, "stream of display $displayId ended: ${e.message}")
        } finally {
            running = false
            runCatching { socket?.close() }
            runCatching { codec?.stop(); codec?.release() }
        }
        return false
    }

    /**
     * Splits the Annex B byte stream into NAL units and feeds the decoder one
     * access unit at a time: any parameter sets and SEI, then the picture.
     */
    private fun decodeLoop(input: InputStream, codec: MediaCodec) {
        var buf = ByteArray(1 shl 20)
        var len = 0
        var nalStart = -1 // offset of the current NAL's start code, -1 before the first
        var scan = 0
        val unit = ByteArrayOutputStream(1 shl 18)

        fun submit() {
            val data = unit.toByteArray()
            unit.reset()
            while (running) {
                val i = codec.dequeueInputBuffer(10_000)
                if (i < 0) continue
                codec.getInputBuffer(i)!!.apply { clear(); put(data) }
                codec.queueInputBuffer(i, 0, data.size, System.nanoTime() / 1000, 0)
                unitsIn++
                return
            }
        }

        while (running) {
            if (len == buf.size) buf = buf.copyOf(buf.size * 2)
            val n = input.read(buf, len, buf.size - len)
            if (n < 0) throw java.io.EOFException("host closed the connection")
            len += n
            bytesIn += n
            // Look for 00 00 01; a NAL is complete once the next start code shows up.
            while (scan + 3 <= len) {
                if (buf[scan] == 0.toByte() && buf[scan + 1] == 0.toByte() && buf[scan + 2] == 1.toByte()) {
                    val codeStart = if (scan > 0 && buf[scan - 1] == 0.toByte()) scan - 1 else scan
                    if (nalStart >= 0) {
                        unit.write(buf, nalStart, codeStart - nalStart)
                        val type = nalType(buf, nalStart)
                        if (type in 1..5) submit()
                    }
                    nalStart = codeStart
                    scan += 3
                } else {
                    scan++
                }
            }
            // Drop what has been consumed so the buffer does not grow without bound.
            if (nalStart > 0) {
                System.arraycopy(buf, nalStart, buf, 0, len - nalStart)
                len -= nalStart
                scan -= nalStart
                nalStart = 0
            }
        }
    }

    private fun nalType(buf: ByteArray, start: Int): Int {
        val header = if (buf[start + 2] == 1.toByte()) start + 3 else start + 4
        return buf[header].toInt() and 0x1F
    }

    /**
     * Shows decoded frames. If several are ready at once, only the newest is
     * drawn: a remote desktop should show the present, not work through a
     * backlog.
     */
    private fun renderLoop(codec: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        var decoded = 0L
        var shown = 0L
        var pending = -1
        var windowStart = System.nanoTime()
        var windowDecoded = 0L
        var windowShown = 0L
        var windowBytes = bytesIn
        var windowUnits = unitsIn
        var nextNote = 150L
        try {
            while (running) {
                val i = codec.dequeueOutputBuffer(info, if (pending >= 0) 0 else 10_000)
                if (i >= 0) {
                    if (pending >= 0) codec.releaseOutputBuffer(pending, false)
                    pending = i
                    decoded++
                    continue
                }
                if (pending >= 0) {
                    codec.releaseOutputBuffer(pending, true)
                    pending = -1
                    shown++
                }
                val now = System.nanoTime()
                val secs = (now - windowStart) / 1e9
                if (secs > 5) {
                    Log.i(
                        TAG,
                        "display %d: in %.1f Mbit/s, %.1f frames/s received, %.1f decoded, %.1f shown".format(
                            displayId,
                            (bytesIn - windowBytes) * 8 / 1e6 / secs,
                            (unitsIn - windowUnits) / secs,
                            (decoded - windowDecoded) / secs,
                            (shown - windowShown) / secs,
                        )
                    )
                    windowStart = now
                    windowDecoded = decoded
                    windowShown = shown
                    windowBytes = bytesIn
                    windowUnits = unitsIn
                }
                if (shown >= nextNote) {
                    nextNote = shown + 150
                    onFrames(shown)
                }
            }
        } catch (e: IllegalStateException) {
            // The codec was released while we were waiting on it.
        }
    }

    private fun sendLoop() {
        while (running) {
            val line = outbox.poll(200, TimeUnit.MILLISECONDS) ?: continue
            val out = socket?.getOutputStream() ?: continue
            runCatching { out.write(line.toByteArray()) }
        }
    }

    /** Queues one input message for the host. */
    fun send(json: String) {
        if (running) outbox.offer(json + "\n")
    }

    companion object {
        private const val TAG = "unafk"
        private const val REQUEST_FPS = 60

        /**
         * Why a host too old to say so sends a test pattern. It can be a Mac or
         * Linux host, so this names the Mac cause without assuming it.
         */
        const val NO_SCREEN_OLD_HOST = "The computer could not capture its screen. " +
            "On a Mac, allow Screen Recording for unafk-host in System Settings → Privacy & Security."

        fun readLine(input: InputStream): String {
            val line = ByteArrayOutputStream()
            while (true) {
                val b = input.read()
                if (b < 0) throw java.io.EOFException("host closed the connection")
                if (b == '\n'.code) return line.toString("UTF-8")
                line.write(b)
            }
        }
    }
}
