package dev.unafk.terminal

/**
 * Where the terminal's keystrokes and size go; the app implements it over SSH.
 *
 * Both methods are called on the main thread and must not block: queue the
 * data and send it from another thread.
 */
interface TerminalLink {
    /** Keystrokes and pasted text, ready to send. The array is not reused. */
    fun write(data: ByteArray)

    /** The terminal now has [cols] columns and [rows] rows. */
    fun resize(cols: Int, rows: Int)
}
