package dev.unafk.android

import android.app.Activity
import android.app.Presentation
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.hardware.display.DisplayManager
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.text.InputType
import android.util.Log
import android.view.Display
import android.view.Gravity
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import dev.unafk.HostAudio
import dev.unafk.ScreenStream
import dev.unafk.Ui
import dev.unafk.shared.R
import org.json.JSONObject
import tsbridge.Tsbridge
import java.net.Socket
import java.util.Locale
import kotlin.concurrent.thread

/**
 * One computer, full screen, driven by a mouse and keyboard plugged into the
 * phone.
 *
 * With a monitor attached the picture goes there and the phone is the control
 * surface: the computer's screens as a map, the other computers, sound and
 * disconnect. Without one the picture fills the phone and the same controls
 * sit in a drawer behind a small handle; in a desktop-mode window on a
 * monitor they are a bar that slides in at the top edge.
 *
 * One of the computer's screens is shown at a time: pushing the pointer past
 * the left or right edge moves on to the next one, the way it would with real
 * monitors side by side.
 *
 * The mouse is not captured: the device's own pointer moves as usual and the
 * app tells the host where it is over the picture. By default that pointer is
 * also the one seen, because it moves at once; the computer's own pointer
 * arrives with the picture, a moment later, and is left out of it.
 *
 * Without a mouse and keyboard the phone's own screen does both jobs: fingers
 * move and click the pointer (directly, or as on a laptop's touchpad), two
 * fingers scroll or pinch to zoom the picture, and the phone's keyboard types
 * into the computer, with a row of the keys it lacks above it.
 */
class StreamActivity : Activity(), DisplayManager.DisplayListener {
    private val ui = Handler(Looper.getMainLooper())
    private val prefs by lazy { getPreferences(Context.MODE_PRIVATE) }

    private lateinit var root: FrameLayout
    private lateinit var videoBox: FrameLayout
    private lateinit var localVideo: SurfaceView

    // The control surface: what the phone shows while the picture is on a monitor.
    private lateinit var surfacePage: ScrollView
    private lateinit var specLine: TextView
    private lateinit var nameView: TextView
    private lateinit var chips: LinearLayout
    private lateinit var banner: Ui.Banner
    private lateinit var screensNote: TextView
    private lateinit var mapCard: LinearLayout
    private lateinit var map: Ui.ScreenMap
    private lateinit var fitIcon: ImageView
    private lateinit var fitLabel: TextView
    private lateinit var opening: LinearLayout
    private lateinit var openingTitle: TextView
    private lateinit var computerList: LinearLayout
    private lateinit var dockSound: ImageView

    // The same controls when they share a surface with the picture.
    private lateinit var handle: LinearLayout
    private lateinit var handleDot: View
    private lateinit var handleLabel: TextView
    private lateinit var hint: TextView
    private lateinit var scrim: View
    private lateinit var drawer: ScrollView
    private lateinit var drawerName: TextView
    private lateinit var drawerStatus: TextView
    private lateinit var drawerBanner: Ui.Banner
    private lateinit var miniMap: Ui.ScreenMap
    private lateinit var miniComputers: LinearLayout
    private lateinit var drawerSound: ImageView
    private lateinit var edgeBar: LinearLayout
    private lateinit var edgeDot: View
    private lateinit var edgeName: TextView
    private lateinit var edgeStatus: TextView
    private lateinit var edgeSound: ImageView
    private lateinit var edgeKeys: ImageView
    private lateinit var edgeFull: ImageView

    // Fingers only: the phone's keyboard, the touchpad switch and the pointer drawn for it.
    private lateinit var tools: LinearLayout
    private lateinit var zoomMap: ZoomMap
    private lateinit var toolKeys: ImageView
    private lateinit var toolPad: ImageView
    private lateinit var keyInput: KeyInput
    private lateinit var keyBar: HorizontalScrollView
    private lateinit var arrow: View
    private val stickyKeys = mutableMapOf<Int, TextView>() // modifier key code to its key in the row

    private lateinit var modal: FrameLayout
    private lateinit var sheet: View
    private lateinit var settings: View
    private lateinit var swapSwitch: Ui.Toggle
    private lateinit var pointerSwitch: Ui.Toggle
    private lateinit var padSwitch: Ui.Toggle

    private data class Chip(val box: LinearLayout, val icon: ImageView, val label: TextView)
    private lateinit var pathChip: Chip
    private lateinit var soundChip: Chip
    private lateinit var inputChip: Chip

    private var full = false
    private var external: Screen? = null
    private var drawerOpen = false
    private var settingsOpen = false
    private var sheetPinned = false
    private var sheetHeld = false
    private var holdArmed = false
    private var edgeHover = false
    private var handlePeek = false
    private var hintShown = false
    private var hintDone = false

    private var names = arrayOf<String>()
    private var ips = arrayOf<String>()
    private var oses = arrayOf<String>()
    private var paths = arrayOf<String>()
    private var screenCounts = intArrayOf()
    private var machine = 0
    private var displays = listOf<JSONObject>() // the computer's screens, left to right
    private var shown = 0 // which of them is on the monitor
    private var stream: ScreenStream? = null
    private var surface: SurfaceHolder? = null // where the picture goes right now
    private var video: SurfaceView? = null
    private var tunnelPort = 0L
    @Volatile private var hostPort = 0
    @Volatile private var relayed = false
    @Volatile private var generation = 0
    @Volatile private var audioGeneration = 0
    @Volatile private var tries = 0 // failed attempts in a row to reach the host or keep the picture
    @Volatile private var paused = false // the host says it refuses connections for now
    private var picture = false // the host has answered for the screen being shown
    private var soundOn = true
    private var swapKeys = true
    private var ownPointer = true
    private var touchpad = false // a finger moves the pointer as on a laptop's touchpad
    private var keysShown = false // the phone's keyboard is up
    private var sticky = 0 // modifiers from the key row, waiting for the next key (meta state bits)
    private var zoom = 1f // how far the picture on the phone is zoomed in
    private var notice: Ui.Notice? = null // something that just happened; shown for a while
    private var noticeUntil = 0L
    private var shownComputers = ""

    // The pointer, as a fraction of the shown screen.
    private var px = 0.5f
    private var py = 0.5f
    private var buttonsHeld = 0

    /** The picture on an attached monitor. */
    private inner class Screen(display: Display) : Presentation(this, display) {
        val video = SurfaceView(context)
        lateinit var sheet: View
        override fun onCreate(savedInstanceState: Bundle?) {
            super.onCreate(savedInstanceState)
            // The monitor has its own sleep timer, separate from the phone's screen:
            // without this it goes dark after a while although the phone stays on.
            window?.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            video.keepScreenOn = true
            sheet = shortcutSheet(context, roomy = true).apply { visibility = View.GONE }
            setContentView(FrameLayout(context).apply {
                setBackgroundColor(Color.BLACK)
                addView(video, FrameLayout.LayoutParams(MATCH, MATCH, Gravity.CENTER))
                addView(sheet, FrameLayout.LayoutParams(Ui.dp(context, 600), WRAP, Gravity.CENTER))
                addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> fit() }
                listenForPointer(this)
            })
            video.holder.addCallback(surfaces)
        }

        // The keyboard follows the pointer: once the mouse is on the monitor, keys
        // arrive at this window, not at the one on the phone.
        override fun dispatchKeyEvent(ev: KeyEvent): Boolean = handleKey(ev) {
            if (it.keyCode == KeyEvent.KEYCODE_BACK) {
                if (it.action == KeyEvent.ACTION_UP) finish()
                true
            } else false
        }
    }

    private val surfaces = object : SurfaceHolder.Callback {
        override fun surfaceCreated(holder: SurfaceHolder) {
            surface = holder
            startStream()
        }
        override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {}
        override fun surfaceDestroyed(holder: SurfaceHolder) {
            if (surface === holder) {
                surface = null
                stream?.stop()
                stream = null
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        names = intent.getStringArrayExtra(EXTRA_NAMES) ?: arrayOf()
        ips = intent.getStringArrayExtra(EXTRA_IPS) ?: arrayOf()
        oses = intent.getStringArrayExtra(EXTRA_OS) ?: arrayOf()
        paths = intent.getStringArrayExtra(EXTRA_PATHS) ?: arrayOf()
        screenCounts = intent.getIntArrayExtra(EXTRA_SCREENS) ?: intArrayOf()
        machine = intent.getIntExtra(EXTRA_INDEX, 0)
        if (ips.isEmpty()) return finish()
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        soundOn = prefs.getBoolean("sound", true)
        swapKeys = prefs.getBoolean("swap", true)
        ownPointer = prefs.getBoolean("ownPointer", true)
        touchpad = prefs.getBoolean("touchpad", false)
        window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)

        localVideo = SurfaceView(this).apply {
            holder.addCallback(surfaces)
            keepScreenOn = true
            addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> applyZoom() }
        }
        arrow = Arrow(this).apply { visibility = View.GONE }
        zoomMap = ZoomMap(this).apply { visibility = View.GONE }
        videoBox = FrameLayout(this).apply {
            addView(localVideo, FrameLayout.LayoutParams(MATCH, MATCH, Gravity.CENTER))
            addView(arrow, FrameLayout.LayoutParams(dp(18), dp(24), Gravity.TOP or Gravity.START))
            addView(zoomMap, FrameLayout.LayoutParams(dp(112), dp(70), Gravity.BOTTOM or Gravity.START).apply { bottomMargin = dp(10); marginStart = dp(10) })
            addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> fit() }
            listenForPointer(this)
        }
        buildSurface()
        buildOverlays()
        root = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
            isFocusable = true
            isFocusableInTouchMode = true
            addView(videoBox, FrameLayout.LayoutParams(MATCH, MATCH))
            addView(surfacePage, FrameLayout.LayoutParams(MATCH, MATCH))
            addView(keyInput, FrameLayout.LayoutParams(1, 1))
            addView(hint, FrameLayout.LayoutParams(WRAP, WRAP, Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL).apply { bottomMargin = dp(14) })
            addView(tools, FrameLayout.LayoutParams(WRAP, dp(40), Gravity.BOTTOM or Gravity.END).apply { bottomMargin = dp(10); marginEnd = dp(10) })
            addView(keyBar, FrameLayout.LayoutParams(MATCH, dp(44), Gravity.BOTTOM))
            addView(handle, FrameLayout.LayoutParams(WRAP, dp(28), Gravity.TOP or Gravity.CENTER_HORIZONTAL).apply { topMargin = dp(10) })
            addView(edgeBar, FrameLayout.LayoutParams(minOf(resources.displayMetrics.widthPixels - dp(32), dp(600)), dp(52), Gravity.TOP or Gravity.CENTER_HORIZONTAL))
            addView(scrim, FrameLayout.LayoutParams(MATCH, MATCH))
            addView(drawer)
            addView(modal, FrameLayout.LayoutParams(MATCH, MATCH))
            // Keep clear of the status bar, camera cutout and gesture bar, and of the keyboard when it is up.
            setOnApplyWindowInsetsListener { v, insets ->
                val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
                val keyboard = insets.getInsets(WindowInsets.Type.ime())
                v.setPadding(bars.left, bars.top, bars.right, maxOf(bars.bottom, keyboard.bottom))
                val up = insets.isVisible(WindowInsets.Type.ime())
                if (up != keysShown) {
                    keysShown = up
                    if (!up) clearSticky()
                    applyChrome()
                }
                insets
            }
        }
        setContentView(root)
        root.requestFocus()
        getSystemService(DisplayManager::class.java).registerDisplayListener(this, ui)
        refresh()
    }

    override fun onStart() {
        super.onStart()
        chooseTarget()
        reconnect()
    }

    override fun onStop() {
        super.onStop()
        generation++
        audioGeneration++
        hostPort = 0
        stream?.stop()
        stream = null
        external?.dismiss()
        external = null
        if (tunnelPort != 0L) Tsbridge.closeTunnel(tunnelPort).also { tunnelPort = 0 }
    }

    override fun onDestroy() {
        super.onDestroy()
        ui.removeCallbacksAndMessages(null)
        if (::root.isInitialized) getSystemService(DisplayManager::class.java).unregisterDisplayListener(this)
    }

    // ---- building the views ----------------------------------------------

    /** A tap target that never takes the keyboard: every key belongs to the computer. */
    private fun <T : View> T.tap(action: () -> Unit): T {
        isClickable = true
        isFocusable = false
        setOnClickListener { action() }
        return this
    }

    private fun lp(top: Int = 0) = LinearLayout.LayoutParams(MATCH, WRAP).apply { topMargin = dp(top) }

    private fun chip(action: (() -> Unit)? = null): Chip {
        val icon = ImageView(this)
        val label = Ui.label(this, "", 13f, Ui.TEXT, caps = false)
        val box = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            background = Ui.box(context, 0, Ui.LINE, 14f)
            setPadding(dp(10), dp(6), dp(10), dp(6))
            addView(icon, LinearLayout.LayoutParams(dp(14), dp(14)))
            addView(label, LinearLayout.LayoutParams(WRAP, WRAP).apply { marginStart = dp(6) })
            if (action != null) tap(action)
        }
        return Chip(box, icon, label)
    }

    private fun Chip.set(res: Int, tint: Int, word: String) {
        icon.setImageResource(res)
        icon.imageTintList = ColorStateList.valueOf(tint)
        label.text = word
    }

    private fun buildSurface() {
        specLine = Ui.label(this, "", 10f, Ui.FAINT)
        nameView = Ui.text(this, "", 32f, Ui.TEXT, 500)
        pathChip = chip()
        soundChip = chip { toggleSound() }
        inputChip = chip()
        chips = LinearLayout(this).apply {
            addView(pathChip.box)
            addView(soundChip.box, LinearLayout.LayoutParams(WRAP, WRAP).apply { marginStart = dp(8) })
            addView(inputChip.box, LinearLayout.LayoutParams(WRAP, WRAP).apply { marginStart = dp(8) })
        }
        banner = Ui.Banner(this)

        val (screensHead, note) = Ui.section(this, "01 — Screens")
        screensNote = note
        map = Ui.ScreenMap(this).apply { onPick = { i -> showScreen(i, 0.5f) } }
        fitIcon = Ui.icon(this, R.drawable.ic_plus, Ui.MUTED, 12f)
        fitLabel = Ui.label(this, "Fit to monitor", 11f, Ui.MUTED)
        mapCard = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = Ui.box(context, Ui.SURFACE)
            addView(map, LinearLayout.LayoutParams(MATCH, dp(124)))
            addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER
                background = Ui.box(context, 0, Ui.FAINT, 2f, dashed = true)
                addView(fitIcon)
                addView(fitLabel, LinearLayout.LayoutParams(WRAP, WRAP).apply { marginStart = dp(6) })
                tap { if (displays.getOrNull(shown)?.optBoolean("virtual") == true) removeFitted() else fitMonitor() }
            }, LinearLayout.LayoutParams(MATCH, dp(36)).apply { setMargins(dp(12), 0, dp(12), dp(12)) })
        }
        openingTitle = Ui.text(this, "", 15f, Ui.TEXT, 500)
        opening = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            background = Ui.box(context, Ui.SURFACE)
            addView(ProgressBar(context).apply { indeterminateTintList = ColorStateList.valueOf(Ui.ACCENT) }, LinearLayout.LayoutParams(dp(40), dp(40)))
            addView(openingTitle, LinearLayout.LayoutParams(WRAP, WRAP).apply { topMargin = dp(14) })
            addView(Ui.label(context, "Picture restarts in about a second"), LinearLayout.LayoutParams(WRAP, WRAP).apply { topMargin = dp(12) })
        }

        val (computersHead, _) = Ui.section(this, "02 — Computers", "CTRL+ALT+↑↓", Ui.FAINT)
        computerList = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = Ui.box(context, Ui.SURFACE)
            clipToOutline = true
        }

        fun key(icon: Int, word: String, accent: Boolean, action: () -> Unit): Pair<View, ImageView> {
            val image = ImageView(this).apply {
                setImageResource(icon)
                imageTintList = ColorStateList.valueOf(if (accent) Ui.INK else Ui.TEXT)
            }
            val column = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                gravity = Gravity.CENTER
                setPadding(0, dp(8), 0, dp(8))
                addView(FrameLayout(context).apply {
                    background = Ui.box(context, if (accent) Ui.ACCENT else Ui.SURFACE2, if (accent) 0 else Ui.EDGE, 28f)
                    addView(image, FrameLayout.LayoutParams(dp(22), dp(22), Gravity.CENTER))
                }, LinearLayout.LayoutParams(dp(56), dp(56)))
                addView(Ui.label(context, word), LinearLayout.LayoutParams(WRAP, WRAP).apply { topMargin = dp(8) })
                tap(action)
            }
            return column to image
        }
        val (soundKey, soundImage) = key(R.drawable.ic_volume_2, "Sound", false) { toggleSound() }
        dockSound = soundImage
        val (keysKey, _) = key(R.drawable.ic_keyboard, "Shortcuts", false) { sheetPinned = !sheetPinned; applySheet() }
        val (leaveKey, _) = key(R.drawable.ic_power, "Disconnect", true) { finish() }

        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(20), dp(12), dp(20), dp(8))
            addView(specLine)
            addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(nameView, LinearLayout.LayoutParams(0, WRAP, 1f))
                addView(FrameLayout(context).apply {
                    background = Ui.box(context, Ui.SURFACE, radius = 22f)
                    addView(Ui.icon(context, R.drawable.ic_sliders_horizontal, Ui.MUTED, 20f), FrameLayout.LayoutParams(dp(20), dp(20), Gravity.CENTER))
                    tap { settingsOpen = true; applySheet() }
                }, LinearLayout.LayoutParams(dp(44), dp(44)))
            }, lp(top = 10))
            addView(chips, lp(top = 10))
            addView(banner, lp(top = 10))
            addView(screensHead, lp(top = 18))
            addView(mapCard, lp(top = 12))
            addView(opening, LinearLayout.LayoutParams(MATCH, dp(172)).apply { topMargin = dp(12) })
            addView(computersHead, lp(top = 18))
            addView(computerList, lp(top = 12))
            addView(View(context), LinearLayout.LayoutParams(MATCH, 0, 1f))
            addView(Ui.divider(context).apply { (layoutParams as LinearLayout.LayoutParams).topMargin = dp(18) })
            addView(LinearLayout(context).apply {
                addView(soundKey, LinearLayout.LayoutParams(0, WRAP, 1f))
                addView(keysKey, LinearLayout.LayoutParams(0, WRAP, 1f))
                addView(leaveKey, LinearLayout.LayoutParams(0, WRAP, 1f))
            }, lp(top = 8))
        }
        surfacePage = ScrollView(this).apply {
            setBackgroundColor(Ui.BG)
            isFillViewport = true
            isFocusable = false
            visibility = View.GONE
            addView(column, FrameLayout.LayoutParams(MATCH, MATCH))
        }
    }

    private fun buildOverlays() {
        // The handle: all that is on the picture when the phone is used alone.
        handleDot = View(this)
        handleLabel = Ui.label(this, "", 12f, Ui.TEXT)
        handle = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            background = Ui.box(context, 0xCC0A0B0D.toInt(), radius = 16f)
            setPadding(dp(14), 0, dp(14), 0)
            addView(handleDot, LinearLayout.LayoutParams(dp(8), dp(8)))
            addView(handleLabel, LinearLayout.LayoutParams(WRAP, WRAP).apply { marginStart = dp(8) })
            addView(Ui.icon(context, R.drawable.ic_chevron_down, Ui.MUTED, 14f).apply { (layoutParams as LinearLayout.LayoutParams).marginStart = dp(8) })
            tap { drawerOpen = true; applyChrome() }
        }
        hint = Ui.label(this, "", 11f, Ui.MUTED).apply {
            background = Ui.box(context, 0xB30A0B0D.toInt(), radius = 14f)
            setPadding(dp(12), dp(6), dp(12), dp(6))
            visibility = View.GONE
        }
        // Beside the picture when fingers are all there is: the keyboard, and the touchpad switch.
        fun tool(res: Int, run: () -> Unit) = ImageView(this).apply {
            setImageResource(res)
            setPadding(dp(10), dp(10), dp(10), dp(10))
            layoutParams = LinearLayout.LayoutParams(dp(40), dp(40))
            tap(run)
        }
        toolKeys = tool(R.drawable.ic_keyboard) { showKeys(true) }
        toolPad = tool(R.drawable.ic_mouse_pointer_2) { setTouchpad(!touchpad) }
        tools = LinearLayout(this).apply {
            background = Ui.box(context, 0xCC0A0B0D.toInt(), radius = 20f)
            visibility = View.GONE
            addView(toolPad)
            addView(toolKeys)
        }
        keyInput = KeyInput(this)
        keyBar = HorizontalScrollView(this).apply {
            setBackgroundColor(Ui.BG)
            isHorizontalScrollBarEnabled = false
            visibility = View.GONE
            isClickable = true
            addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL
                setPadding(dp(6), 0, dp(6), 0)
                fun key(word: String, run: (TextView) -> Unit) = Ui.label(context, word, 13f, Ui.TEXT, caps = false).apply {
                    gravity = Gravity.CENTER
                    background = Ui.pressable(context, Ui.SURFACE, stroke = Ui.LINE)
                    minWidth = dp(44)
                    setPadding(dp(10), 0, dp(10), 0)
                    layoutParams = LinearLayout.LayoutParams(WRAP, dp(34)).apply { marginEnd = dp(6) }
                    tap { run(this) }
                }
                fun plain(word: String, code: Int) = addView(key(word) { tapKey(code) })
                fun modifier(word: String, code: Int, bit: Int) = addView(key(word) { toggleSticky(bit) }.also { stickyKeys[bit] = it })
                plain("esc", KeyEvent.KEYCODE_ESCAPE)
                plain("tab", KeyEvent.KEYCODE_TAB)
                modifier("ctrl", KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON)
                modifier("alt", KeyEvent.KEYCODE_ALT_LEFT, KeyEvent.META_ALT_ON or KeyEvent.META_ALT_LEFT_ON)
                modifier("⌘", KeyEvent.KEYCODE_META_LEFT, KeyEvent.META_META_ON or KeyEvent.META_META_LEFT_ON)
                plain("←", KeyEvent.KEYCODE_DPAD_LEFT)
                plain("↓", KeyEvent.KEYCODE_DPAD_DOWN)
                plain("↑", KeyEvent.KEYCODE_DPAD_UP)
                plain("→", KeyEvent.KEYCODE_DPAD_RIGHT)
                plain("del", KeyEvent.KEYCODE_FORWARD_DEL)
                addView(key("hide") { showKeys(false) })
            })
        }
        scrim = View(this).apply {
            setBackgroundColor(0x80000000.toInt())
            visibility = View.GONE
            tap { drawerOpen = false; applyChrome() }
        }

        // The drawer.
        drawerName = Ui.text(this, "", 18f, Ui.TEXT, 600)
        drawerStatus = Ui.label(this, "", 11f, Ui.OK)
        drawerBanner = Ui.Banner(this)
        miniMap = Ui.ScreenMap(this, mini = true).apply { onPick = { i -> showScreen(i, 0.5f) } }
        miniComputers = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        fun action(icon: Int, tint: Int, word: String, run: () -> Unit): Pair<View, ImageView> {
            val image = Ui.icon(this, icon, tint, 16f)
            return LinearLayout(this).apply {
                gravity = Gravity.CENTER
                background = Ui.pressable(context, Ui.SURFACE)
                addView(image)
                addView(Ui.label(context, word), LinearLayout.LayoutParams(WRAP, WRAP).apply { marginStart = dp(6) })
                tap(run)
            } to image
        }
        val (soundAction, soundImage) = action(R.drawable.ic_volume_2, Ui.TEXT, "Sound") { toggleSound() }
        drawerSound = soundImage
        val (fullAction, _) = action(R.drawable.ic_maximize, Ui.TEXT, "Full") { drawerOpen = false; setFull(!full) }
        val (leaveAction, _) = action(R.drawable.ic_power, Ui.ERR, "Leave") { finish() }
        drawer = ScrollView(this).apply {
            background = Ui.box(context, Ui.BG, Ui.LINE, 0f)
            visibility = View.GONE
            isFocusable = false
            isClickable = true // a tap on the drawer itself must not fall through to the picture
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                setPadding(dp(16), dp(16), dp(16), dp(16))
                addView(LinearLayout(context).apply {
                    gravity = Gravity.CENTER_VERTICAL
                    addView(LinearLayout(context).apply {
                        orientation = LinearLayout.VERTICAL
                        addView(drawerName)
                        addView(drawerStatus, LinearLayout.LayoutParams(WRAP, WRAP).apply { topMargin = dp(2) })
                    }, LinearLayout.LayoutParams(0, WRAP, 1f))
                    addView(Ui.icon(context, R.drawable.ic_sliders_horizontal, Ui.MUTED, 20f).apply {
                        setPadding(0, 0, 0, 0)
                        tap { drawerOpen = false; settingsOpen = true; applyChrome(); applySheet() }
                    })
                    addView(Ui.icon(context, R.drawable.ic_x, Ui.MUTED, 20f).apply {
                        (layoutParams as LinearLayout.LayoutParams).marginStart = dp(16)
                        tap { drawerOpen = false; applyChrome() }
                    })
                })
                addView(drawerBanner, lp(top = 14))
                addView(miniMap, LinearLayout.LayoutParams(MATCH, dp(70)).apply { topMargin = dp(14) })
                addView(miniComputers, lp(top = 14))
                addView(LinearLayout(context).apply {
                    addView(soundAction, LinearLayout.LayoutParams(0, MATCH, 1f))
                    addView(fullAction, LinearLayout.LayoutParams(0, MATCH, 1f).apply { marginStart = dp(8) })
                    addView(leaveAction, LinearLayout.LayoutParams(0, MATCH, 1f).apply { marginStart = dp(8) })
                }, LinearLayout.LayoutParams(MATCH, dp(48)).apply { topMargin = dp(14) })
            })
        }

        // The bar that slides in at the top edge under a mouse.
        edgeDot = View(this)
        edgeName = Ui.text(this, "", 14f, Ui.TEXT, 600)
        edgeStatus = Ui.label(this, "", 13f, Ui.MUTED, caps = false)
        fun edgeIcon(res: Int, tint: Int, run: () -> Unit) = ImageView(this).apply {
            setImageResource(res)
            imageTintList = ColorStateList.valueOf(tint)
            setPadding(dp(7), dp(7), dp(7), dp(7))
            layoutParams = LinearLayout.LayoutParams(dp(32), dp(32))
            tap(run)
        }
        edgeSound = edgeIcon(R.drawable.ic_volume_2, Ui.MUTED) { toggleSound() }
        edgeKeys = edgeIcon(R.drawable.ic_keyboard, Ui.MUTED) { sheetPinned = !sheetPinned; applySheet() }
        edgeFull = edgeIcon(R.drawable.ic_minimize, Ui.MUTED) { setFull(!full) }
        edgeBar = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            background = Ui.box(context, Ui.BG, Ui.LINE, 4f)
            setPadding(dp(16), 0, dp(9), 0)
            visibility = View.GONE
            isClickable = true
            addView(edgeDot, LinearLayout.LayoutParams(dp(8), dp(8)))
            addView(edgeName, LinearLayout.LayoutParams(WRAP, WRAP).apply { marginStart = dp(14) })
            addView(edgeStatus, LinearLayout.LayoutParams(0, WRAP, 1f).apply { marginStart = dp(14) })
            addView(edgeIcon(R.drawable.ic_monitor_smartphone, Ui.MUTED) { drawerOpen = true; applyChrome() })
            addView(edgeSound)
            addView(edgeKeys)
            addView(edgeFull)
            addView(edgeIcon(R.drawable.ic_power, Ui.ERR) { finish() })
            // It stays while the mouse is on it and leaves a moment after.
            setOnHoverListener { _, ev ->
                when (ev.actionMasked) {
                    MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_HOVER_MOVE -> ui.removeCallbacks(hideEdge)
                    MotionEvent.ACTION_HOVER_EXIT -> { ui.removeCallbacks(hideEdge); ui.postDelayed(hideEdge, 600) }
                }
                false
            }
        }

        // Shortcuts and settings, over everything else.
        sheet = shortcutSheet(this, roomy = false).apply { visibility = View.GONE }
        swapSwitch = Ui.Toggle(this)
        pointerSwitch = Ui.Toggle(this)
        padSwitch = Ui.Toggle(this)
        fun setting(title: String, sub: String, toggle: Ui.Toggle, run: () -> Unit) = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, dp(12), 0, dp(12))
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                addView(Ui.text(context, title, 15f))
                addView(Ui.label(context, sub, 11f, Ui.MUTED), LinearLayout.LayoutParams(WRAP, WRAP).apply { topMargin = dp(3) })
            }, LinearLayout.LayoutParams(0, WRAP, 1f).apply { marginEnd = dp(12) })
            addView(toggle)
            tap(run)
        }
        settings = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = Ui.box(context, Ui.BG, Ui.LINE)
            setPadding(dp(20), dp(20), dp(20), dp(12))
            visibility = View.GONE
            isClickable = true
            addView(Ui.text(context, "Settings", 22f, Ui.TEXT, 600))
            addView(setting("Ctrl works as ⌘", "And ⌘ as Ctrl. Android keeps ⌘ shortcuts for itself", swapSwitch) {
                swapKeys = !swapKeys
                prefs.edit().putBoolean("swap", swapKeys).apply()
                refresh()
            }, lp(top = 12))
            addView(Ui.divider(context))
            addView(setting("Instant pointer", "This device's arrow, which moves at once", pointerSwitch) {
                ownPointer = !ownPointer
                prefs.edit().putBoolean("ownPointer", ownPointer).apply()
                applyPointer()
                startStream() // the computer's pointer is put into or left out of the picture
                refresh()
            })
            addView(Ui.divider(context))
            addView(setting("Touchpad", "A finger moves the pointer from where it is, as on a laptop", padSwitch) {
                setTouchpad(!touchpad)
            })
            addView(Ui.divider(context))
            addView(Ui.label(context, "Done", 12f, Ui.ACCENT, bold = true).apply {
                gravity = Gravity.END
                setPadding(0, dp(16), 0, dp(8))
                tap { settingsOpen = false; applySheet() }
            }, lp())
        }
        modal = FrameLayout(this).apply {
            setBackgroundColor(0x99000000.toInt())
            visibility = View.GONE
            setPadding(dp(16), dp(16), dp(16), dp(16))
            addView(ScrollView(context).apply {
                isFocusable = false
                addView(FrameLayout(context).apply {
                    addView(sheet, FrameLayout.LayoutParams(MATCH, WRAP))
                    addView(settings, FrameLayout.LayoutParams(MATCH, WRAP))
                })
            }, FrameLayout.LayoutParams(minOf(resources.displayMetrics.widthPixels - dp(32), dp(600)), WRAP, Gravity.CENTER))
            tap { sheetPinned = false; settingsOpen = false; applySheet() }
        }
    }

    /** The list of shortcuts. Shown while Ctrl+Alt is held, on whichever surface the user is looking at. */
    private fun shortcutSheet(c: Context, roomy: Boolean): View {
        fun d(v: Int) = Ui.dp(c, v)
        fun keycap(word: String, color: Int) = Ui.label(c, word, 12f, color).apply {
            background = Ui.box(c, Ui.SURFACE2, Ui.LINE, 2f)
            setPadding(d(9), d(4), d(9), d(4))
        }
        fun row(what: String, key: String) = LinearLayout(c).apply {
            orientation = LinearLayout.VERTICAL
            addView(LinearLayout(c).apply {
                gravity = Gravity.CENTER_VERTICAL
                minimumHeight = d(43)
                addView(Ui.text(c, what, 15f), LinearLayout.LayoutParams(0, WRAP, 1f))
                addView(keycap("Ctrl", Ui.MUTED))
                addView(keycap("Alt", Ui.MUTED), LinearLayout.LayoutParams(WRAP, WRAP).apply { marginStart = d(6) })
                addView(keycap(key, Ui.ACCENT), LinearLayout.LayoutParams(WRAP, WRAP).apply { marginStart = d(6) })
            })
            addView(Ui.divider(c))
        }
        fun top(v: Int) = LinearLayout.LayoutParams(MATCH, WRAP).apply { topMargin = d(v) }
        val pad = d(if (roomy) 32 else 20)
        return LinearLayout(c).apply {
            orientation = LinearLayout.VERTICAL
            background = Ui.box(c, Ui.BG, Ui.LINE)
            setPadding(pad, pad, pad, pad)
            addView(LinearLayout(c).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(Ui.text(c, "Keyboard shortcuts", 22f, Ui.TEXT, 600), LinearLayout.LayoutParams(0, WRAP, 1f))
                if (roomy) addView(Ui.label(c, "Hold Ctrl+Alt to see this"))
            })
            addView(Ui.label(c, "Move around", 11f, Ui.FAINT, bold = true), top(24))
            addView(row("Next / previous computer", "↑ ↓"), top(4))
            addView(row("Next / previous screen", "← →"))
            addView(row("Fit screen to monitor", "N"))
            addView(Ui.label(c, "Window", 11f, Ui.FAINT, bold = true), top(24))
            addView(row("Show or hide controls", "F"), top(4))
            addView(row("Disconnect", "Q"))
            addView(row("This list", "/"))
            addView(Ui.label(c, "Release Ctrl+Alt to close. Every other key goes to the computer.").apply { setLineSpacing(0f, 1.3f) }, top(24))
        }
    }

    // ---- what is shown ----------------------------------------------------

    /** What needs saying right now, most pressing first; null when all is well. */
    private fun currentNotice(name: String): Ui.Notice? {
        notice?.let { if (SystemClock.uptimeMillis() < noticeUntil) return it else notice = null }
        val s = stream
        return when {
            paused -> Ui.Notice(Ui.Tone.WARN, R.drawable.ic_plug_zap, "Paused at the computer", "$name takes no new connections for now.")
            tries >= 3 -> Ui.Notice(Ui.Tone.BAD, R.drawable.ic_plug_zap, "Host not responding", "Is unafk host running on $name?")
            tries >= 1 -> Ui.Notice(Ui.Tone.INFO, R.drawable.ic_refresh_cw, "Reconnecting to $name", "Try $tries. It keeps trying until you leave.")
            s != null && picture && !s.screenOk ->
                Ui.Notice(Ui.Tone.BAD, R.drawable.ic_monitor_x, "Screen capture is off", "Showing a test pattern. " + (s.screenWhy ?: ScreenStream.NO_SCREEN_OLD_HOST))
            s != null && picture && !s.controlOk ->
                Ui.Notice(Ui.Tone.BAD, R.drawable.ic_mouse_pointer_ban, "Input is off", "Mouse and keyboard do nothing. Allow it on the Mac: Privacy → Accessibility.")
            s != null && picture && ownPointer && s.pointerInPicture ->
                Ui.Notice(Ui.Tone.WARN, R.drawable.ic_package, "Older host", "Update the host on this Mac to use instant pointer and fit to monitor.")
            relayed && hostPort != 0 -> Ui.Notice(Ui.Tone.WARN, R.drawable.ic_route, "Relayed connection", "Slower path: lower picture quality, no sound.")
            else -> null
        }
    }

    /** Shows [n] for [millis], then whatever the state calls for. */
    private fun flash(n: Ui.Notice?, millis: Long = 6000) {
        notice = n
        noticeUntil = SystemClock.uptimeMillis() + millis
        ui.removeCallbacks(refreshLater)
        if (n != null) ui.postDelayed(refreshLater, millis + 50)
        refresh()
    }

    private val refreshLater = Runnable { refresh() }

    private fun tiles(): List<Ui.ScreenMap.Tile> {
        // A newer host says where each screen is and how large, in the same unit.
        // Without that they are drawn side by side in their pixel sizes.
        val arranged = displays.isNotEmpty() && displays.all { it.optDouble("pw", 0.0) > 0 }
        val tallest = displays.maxOfOrNull { it.optInt("h") } ?: 0
        var x = 0f
        return displays.map { d ->
            val name = d.optString("name")
            if (arranged) Ui.ScreenMap.Tile(d.optDouble("x").toFloat(), d.optDouble("y").toFloat(), d.optDouble("pw").toFloat(), d.optDouble("ph").toFloat(), name)
            else Ui.ScreenMap.Tile(x, (tallest - d.optInt("h")) / 2f, d.optInt("w").toFloat(), d.optInt("h").toFloat(), name).also { x += d.optInt("w") }
        }
    }

    /** Brings every label, light and list in line with the state. Main thread. */
    private fun refresh() {
        if (!::root.isInitialized) return
        val name = names.getOrElse(machine) { "computer" }
        val d = displays.getOrNull(shown)
        val n = currentNotice(name)
        val connected = hostPort != 0 && d != null
        val light = when {
            n?.tone == Ui.Tone.BAD -> Ui.ERR
            n?.tone == Ui.Tone.WARN -> Ui.WARN
            !connected || !picture -> Ui.ACCENT
            else -> Ui.OK
        }
        val canHear = soundOn && !relayed
        val soundIcon = if (canHear) R.drawable.ic_volume_2 else R.drawable.ic_volume_x
        val pathWord = if (relayed) "relayed" else "direct"

        // The control surface.
        specLine.text = "UNAFK · CONTROL SURFACE · ${ips[machine]}"
        nameView.text = name
        chips.visibility = if (connected) View.VISIBLE else View.GONE
        if (relayed) pathChip.set(R.drawable.ic_route, Ui.WARN, "Relayed") else pathChip.set(R.drawable.ic_zap, Ui.OK, "Direct")
        soundChip.set(soundIcon, if (canHear) Ui.TEXT else Ui.MUTED, if (relayed) "No sound" else if (soundOn) "Sound" else "Muted")
        if (stream?.controlOk != false) inputChip.set(R.drawable.ic_mouse_pointer_2, Ui.TEXT, "Input ok")
        else inputChip.set(R.drawable.ic_mouse_pointer_ban, Ui.ERR, "View only")
        banner.show(n)
        screensNote.text = when {
            d == null -> "connecting…"
            !picture -> "switching…"
            else -> "${shown + 1} of ${displays.size} · ${d.optInt("w")}×${d.optInt("h")}"
        }
        mapCard.visibility = if (d != null) View.VISIBLE else View.GONE
        opening.visibility = if (d != null) View.GONE else View.VISIBLE
        openingTitle.text = "Opening $name · main screen"
        val all = tiles()
        map.tiles = all
        map.current = shown
        miniMap.tiles = all
        miniMap.current = shown
        val fitted = d?.optBoolean("virtual") == true
        fitIcon.setImageResource(if (fitted) R.drawable.ic_x else R.drawable.ic_plus)
        fitLabel.text = if (fitted) "REMOVE FITTED SCREEN" else "FIT TO MONITOR"
        dockSound.setImageResource(soundIcon)
        listComputers(connected)

        // The handle, the drawer and the edge bar.
        handleDot.setBackgroundColor(light)
        handleLabel.text = (if (d != null) "$name · ${shown + 1}/${displays.size}" else "$name · …").uppercase(Locale.ROOT)
        drawerName.text = name
        drawerStatus.text = when {
            !connected -> "CONNECTING…"
            relayed -> "RELAYED · NO SOUND"
            else -> "DIRECT · SOUND ${if (soundOn) "ON" else "OFF"}"
        }
        drawerStatus.setTextColor(light)
        drawerBanner.show(n)
        drawerSound.setImageResource(soundIcon)
        edgeDot.setBackgroundColor(light)
        edgeName.text = name
        edgeStatus.text = if (d != null) "Screen ${shown + 1} of ${displays.size} · $pathWord" else "connecting…"
        edgeSound.setImageResource(soundIcon)
        edgeFull.setImageResource(if (full) R.drawable.ic_minimize else R.drawable.ic_maximize)
        swapSwitch.on = swapKeys
        pointerSwitch.on = ownPointer
        padSwitch.on = touchpad
        applyChrome()
    }

    /** The computers that can be reached: a tap goes to that one. */
    private fun listComputers(connected: Boolean) {
        // Only rebuilt when something changed, so that a tap in progress is not lost.
        val key = "$machine|$connected|$relayed|${displays.size}|${ips.size}"
        if (key == shownComputers) return
        shownComputers = key
        computerList.removeAllViews()
        miniComputers.removeAllViews()
        for (i in ips.indices) {
            val name = names.getOrElse(i) { ips[i] }
            val current = i == machine
            val relay = if (current) relayed else paths.getOrElse(i) { "" } == "relay"
            val count = if (current) displays.size else screenCounts.getOrElse(i) { 0 }
            val meta = listOfNotNull(
                if (count > 0) "$count ${if (count == 1) "screen" else "screens"}" else null,
                if (current && !connected) null else if (relay) "relayed" else "direct",
            ).joinToString(" · ")
            if (i > 0) computerList.addView(Ui.divider(this))
            computerList.addView(Ui.DeviceRow(this).apply {
                set(Ui.deviceIcon(name, oses.getOrElse(i) { "" }), name, meta, if (relay) Ui.WARN else Ui.MUTED, current)
                if (current) {
                    tag(if (connected) "VIEWING" else "OPENING", Ui.ACCENT)
                    setBackgroundColor(Ui.SURFACE2)
                } else {
                    dot(if (relay) Ui.WARN else Ui.OK)
                    background = Ui.pressable(context, 0, Ui.SURFACE2, radius = 0f)
                    tap { switchMachine(i - machine) }
                }
            }, LinearLayout.LayoutParams(MATCH, WRAP))
            miniComputers.addView(LinearLayout(this).apply {
                gravity = Gravity.CENTER_VERTICAL
                setPadding(dp(12), 0, dp(12), 0)
                background = if (current) Ui.box(context, Ui.SURFACE2) else Ui.pressable(context, 0)
                addView(View(context).apply { setBackgroundColor(if (relay) Ui.WARN else Ui.OK) }, LinearLayout.LayoutParams(dp(8), dp(8)))
                addView(Ui.text(context, name, 14f, if (current) Ui.TEXT else Ui.MUTED, if (current) 600 else 400), LinearLayout.LayoutParams(WRAP, WRAP).apply { marginStart = dp(10) })
                if (!current) tap { switchMachine(i - machine) }
            }, LinearLayout.LayoutParams(MATCH, dp(40)).apply { if (i > 0) topMargin = dp(4) })
        }
    }

    /** True when this window is on a monitor itself (desktop mode): the controls are then used with a mouse. */
    private fun onMonitor() = (display?.displayId ?: Display.DEFAULT_DISPLAY) != Display.DEFAULT_DISPLAY

    /** Decides which of the handle, the drawer and the edge bar are on the picture. */
    private fun applyChrome() {
        val sharing = external == null // picture and controls on the same surface
        surfacePage.visibility = if (sharing) View.GONE else View.VISIBLE
        val mouse = onMonitor()
        handle.visibility = if (sharing && !mouse && !drawerOpen && (!full || handlePeek)) View.VISIBLE else View.GONE
        edgeBar.visibility = if (sharing && !drawerOpen && (edgeHover || (mouse && !full))) View.VISIBLE else View.GONE
        hint.visibility = if (sharing && hintShown && !drawerOpen && !keysShown) View.VISIBLE else View.GONE
        hint.text = if (touchpad) "Slide to move · tap to click · two fingers: tap for right click, drag to scroll, pinch to zoom · zoomed: drag the map to move"
        else "Touch to point · tap to click · hold for right click · two fingers scroll, pinch to zoom · zoomed: drag the map to move"
        // Fingers only: with a mouse on a monitor there is a keyboard too.
        tools.visibility = if (sharing && !mouse && !drawerOpen && !keysShown && (!full || handlePeek)) View.VISIBLE else View.GONE
        toolPad.imageTintList = ColorStateList.valueOf(if (touchpad) Ui.ACCENT else Ui.TEXT)
        toolKeys.imageTintList = ColorStateList.valueOf(Ui.TEXT)
        keyBar.visibility = if (sharing && keysShown) View.VISIBLE else View.GONE
        // The row of keys sits on the picture's bottom edge; make room for it.
        (videoBox.layoutParams as? FrameLayout.LayoutParams)?.let {
            val room = if (sharing && keysShown) dp(44) else 0
            if (it.bottomMargin != room) { it.bottomMargin = room; videoBox.layoutParams = it }
        }
        placeArrow()
        scrim.visibility = if (sharing && drawerOpen) View.VISIBLE else View.GONE
        if (sharing && drawerOpen && drawer.visibility != View.VISIBLE) {
            // Beside the picture on a wide window, under it on a tall one.
            val wide = root.width >= root.height
            drawer.layoutParams = if (wide) FrameLayout.LayoutParams(dp(300), MATCH, Gravity.END) else FrameLayout.LayoutParams(MATCH, WRAP, Gravity.BOTTOM)
        }
        drawer.visibility = if (sharing && drawerOpen) View.VISIBLE else View.GONE
    }

    private val hideEdge = Runnable { edgeHover = false; applyChrome() }
    private val showEdge = Runnable { edgeHover = true; applyChrome() }
    private val hidePeek = Runnable { handlePeek = false; applyChrome() }
    private val hideHint = Runnable { hintShown = false; applyChrome() }

    private fun applySheet() {
        val keys = sheetPinned || sheetHeld
        sheet.visibility = if (keys && !settingsOpen) View.VISIBLE else View.GONE
        settings.visibility = if (settingsOpen) View.VISIBLE else View.GONE
        modal.visibility = if (keys || settingsOpen) View.VISIBLE else View.GONE
        // With the picture on a monitor that is where the user is looking.
        external?.sheet?.visibility = if (keys) View.VISIBLE else View.GONE
        edgeKeys.imageTintList = ColorStateList.valueOf(if (keys) Ui.ACCENT else Ui.MUTED)
    }

    /**
     * Full screen hides the handle and the system's own bars, and asks a
     * desktop windowing system to give the window the whole display.
     */
    private fun setFull(on: Boolean) {
        if (external != null && on) return // the picture already has the whole monitor
        full = on
        window.insetsController?.let {
            if (on) {
                it.systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                it.hide(WindowInsets.Type.systemBars())
            } else it.show(WindowInsets.Type.systemBars())
        }
        if (android.os.Build.VERSION.SDK_INT >= 34) runCatching {
            requestFullscreenMode(if (on) FULLSCREEN_MODE_REQUEST_ENTER else FULLSCREEN_MODE_REQUEST_EXIT, null)
        }
        if (on) Toast.makeText(this, if (onMonitor()) "Hold Ctrl+Alt to see the shortcuts" else "Touch the top edge for the controls", Toast.LENGTH_LONG).show()
        Log.i(TAG, "full screen ${if (on) "on" else "off"}")
        refresh()
    }

    private var autoFull = true

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        // Opened in a window on a monitor (desktop mode): take the whole display, once.
        if (hasFocus && autoFull && external == null && onMonitor()) {
            autoFull = false
            setFull(true)
        }
    }

    // ---- where the picture goes -------------------------------------------

    override fun onDisplayAdded(displayId: Int) = chooseTarget()
    override fun onDisplayRemoved(displayId: Int) = chooseTarget()
    override fun onDisplayChanged(displayId: Int) {}

    /**
     * Puts the picture on an attached monitor if there is one, otherwise in
     * this window. If the system already runs this window on the monitor
     * (desktop mode), the picture simply stays in the window.
     */
    private fun chooseTarget() {
        val own = display?.displayId ?: Display.DEFAULT_DISPLAY
        val monitor = if (own != Display.DEFAULT_DISPLAY) null
        else getSystemService(DisplayManager::class.java).let { dm ->
            // In desktop mode the monitor is an ordinary screen and may not be offered for presentations.
            dm.getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION).firstOrNull()
                ?: dm.displays.firstOrNull {
                    it.displayId != Display.DEFAULT_DISPLAY && it.state != Display.STATE_OFF && it.flags and Display.FLAG_PRIVATE == 0
                }
        }
        if (monitor?.displayId == external?.display?.displayId && (monitor != null || video === localVideo)) return
        external?.dismiss()
        external = null
        if (monitor != null) {
            localVideo.visibility = View.GONE // frees its surface, which stops the stream
            val screen = Screen(monitor)
            val shownOk = runCatching { screen.show() }.onFailure { Log.w(TAG, "no picture on display ${monitor.displayId}: $it") }.isSuccess
            if (shownOk) {
                external = screen
                video = screen.video
                if (full) setFull(false)
                drawerOpen = false
                // The phone only shows the controls now; no need to light the room with it.
                window.attributes = window.attributes.apply { screenBrightness = 0.05f }
                Log.i(TAG, "picture on display ${monitor.displayId} (${monitor.name})")
                refresh()
                applySheet()
                return
            }
        }
        video = localVideo
        localVideo.visibility = View.VISIBLE
        window.attributes = window.attributes.apply { screenBrightness = WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE }
        refresh()
    }

    /** Letterboxes the picture, keeping the computer screen's shape. */
    private fun fit() {
        val v = video ?: return
        val s = stream ?: return
        val box = v.parent as? View ?: return
        if (box.width == 0 || box.height == 0) return
        val scale = minOf(box.width.toFloat() / s.videoW, box.height.toFloat() / s.videoH)
        val lp = v.layoutParams
        val w = (s.videoW * scale).toInt()
        val h = (s.videoH * scale).toInt()
        if (lp.width != w || lp.height != h) {
            lp.width = w
            lp.height = h
            v.layoutParams = lp
        }
    }

    // ---- connection -------------------------------------------------------

    private fun reconnect() {
        val mine = ++generation
        thread(name = "connect") { connect(mine) }
    }

    /** Reaches the host, retrying until it answers, then starts the picture and the sound. */
    private fun connect(mine: Int) {
        val name = names.getOrElse(machine) { "computer" }
        val ip = ips[machine]
        tries = 0
        paused = false
        ui.post { refresh() }
        while (generation == mine) {
            try {
                if (tunnelPort != 0L) Tsbridge.closeTunnel(tunnelPort)
                tunnelPort = Tsbridge.openTunnel(ip, HOST_PORT)
                val port = tunnelPort.toInt()
                val path = Tsbridge.pathTo(ip)
                relayed = path.startsWith("relay")
                val reply = Socket("127.0.0.1", port).use { s ->
                    s.soTimeout = 8000
                    s.getOutputStream().write("{\"cmd\":\"displays\"}\n".toByteArray())
                    JSONObject(ScreenStream.readLine(s.getInputStream()))
                }
                paused = reply.optString("error") == "paused"
                val list = reply.optJSONArray("displays") ?: throw java.io.IOException(reply.optString("error", "no screens"))
                if (generation != mine) return
                val sorted = (0 until list.length()).map { list.getJSONObject(it) }
                    .sortedWith(compareBy({ it.optDouble("x") }, { it.optDouble("y") }))
                hostPort = port
                tries = 0
                ui.post {
                    if (generation != mine) return@post
                    displays = sorted
                    // A screen made earlier to fit this monitor comes first, otherwise the main one.
                    val (mw, mh) = monitorSize()
                    shown = sorted.indexOfFirst { it.optBoolean("virtual") && it.optInt("w") == mw && it.optInt("h") == mh }
                    val fitted = shown >= 0
                    if (shown < 0) shown = sorted.indexOfFirst { it.optBoolean("main") }.coerceAtLeast(0)
                    startStream()
                    // The host drops fitted screens once nobody is connected; ask again where one was wanted.
                    if (!fitted && prefs.getBoolean("fit:$ip", false)) fitMonitor()
                }
                startSound(mine, port)
                return
            } catch (e: Exception) {
                if (generation != mine) return
                Log.w(TAG, "cannot reach host on $name: ${e.message}")
                tries++
                ui.post { refresh() }
                Thread.sleep(2000)
            }
        }
    }

    /** Plays the computer's sound, unless it is switched off or the path is too slow for it. */
    private fun startSound(mine: Int, port: Int) {
        val sound = ++audioGeneration
        // Uncompressed sound is about 1.5 Mbit/s: fine direct, too much for a relay.
        if (relayed || !soundOn || port == 0) return
        thread(name = "audio") { HostAudio.play(port) { generation == mine && audioGeneration == sound } }
    }

    private fun toggleSound() {
        if (relayed) {
            flash(Ui.Notice(Ui.Tone.WARN, R.drawable.ic_route, "No sound on a relayed connection", "The path is too slow for it."), 4000)
            return
        }
        soundOn = !soundOn
        prefs.edit().putBoolean("sound", soundOn).apply()
        startSound(generation, hostPort)
        refresh()
    }

    /** The size of the display the picture is on, in pixels, wider than tall. */
    private fun monitorSize(): Pair<Int, Int> {
        val mode = (video?.display ?: display)?.mode ?: return 1920 to 1080
        val w = maxOf(mode.physicalWidth, mode.physicalHeight)
        val h = minOf(mode.physicalWidth, mode.physicalHeight)
        return minOf(w, 3840) to minOf(h, 2160)
    }

    /** Sends the host a screen command and returns its screens afterwards, left to right. */
    private fun screenCommand(json: String): List<JSONObject> = Socket("127.0.0.1", hostPort).use { s ->
        s.soTimeout = 15000
        s.getOutputStream().write((json + "\n").toByteArray())
        val list = JSONObject(ScreenStream.readLine(s.getInputStream())).getJSONArray("displays")
        (0 until list.length()).map { list.getJSONObject(it) }.sortedWith(compareBy({ it.optDouble("x") }, { it.optDouble("y") }))
    }

    /**
     * Gives the computer an extra screen exactly the size of this monitor and
     * shows it, so the picture fills the monitor whatever shape the computer's
     * real screens have.
     */
    private fun fitMonitor() {
        if (hostPort == 0) return
        val (w, h) = monitorSize()
        val had = displays.map { it.optLong("id") }.toSet()
        val existing = displays.indexOfFirst { it.optBoolean("virtual") && it.optInt("w") == w && it.optInt("h") == h }
        if (existing >= 0) { showScreen(existing, 0.5f); return }
        flash(Ui.Notice(Ui.Tone.INFO, R.drawable.ic_monitor_up, "Adding fitted screen…", "$w×$h to match this monitor."), 20000)
        thread(name = "fit") {
            val result = runCatching { screenCommand("""{"cmd":"add","w":$w,"h":$h,"take":true}""") }
            ui.post {
                val list = result.getOrNull()
                val made = list?.indexOfFirst { it.optLong("id") !in had } ?: -1
                if (list == null || made < 0) {
                    Log.w(TAG, "fit: no new screen (${result.exceptionOrNull()?.message})")
                    flash(Ui.Notice(Ui.Tone.WARN, R.drawable.ic_package, "No screen was added", "The host on this computer may be too old. Update it."))
                    return@post
                }
                Log.i(TAG, "fit: added ${w}x$h as display ${list[made].optLong("id")}")
                prefs.edit().putBoolean("fit:${ips[machine]}", true).apply()
                displays = list
                shown = made
                px = 0.5f
                flash(null)
                startStream()
            }
        }
    }

    /** Takes away the extra screen being shown, if it is one the host made. */
    private fun removeFitted() {
        val d = displays.getOrNull(shown) ?: return
        if (!d.optBoolean("virtual") || hostPort == 0) return
        prefs.edit().remove("fit:${ips[machine]}").apply()
        thread(name = "unfit") {
            val result = runCatching { screenCommand("""{"cmd":"remove","id":${d.optLong("id")}}""") }
            ui.post {
                val list = result.getOrNull() ?: return@post
                displays = list
                shown = list.indexOfFirst { it.optBoolean("main") }.coerceAtLeast(0)
                startStream()
            }
        }
    }

    /** Shows screen [shown] on the current surface, replacing whatever was streaming. */
    private fun startStream() {
        val holder = surface ?: return
        val d = displays.getOrNull(shown) ?: return
        if (hostPort == 0) return
        stream?.stop()
        picture = false
        zoom = 1f
        applyZoom()
        // No point asking for more rows than the monitor has.
        val rows = (video?.display ?: display)?.mode?.physicalHeight ?: 1080
        val height = if (relayed) 720 else minOf(maxOf(rows, 720), 1440)
        val kbps = if (relayed) 3000 else if (height > 1080) 20000 else 14000
        val s = ScreenStream(d.getLong("id"), { hostPort }, { height }, { kbps })
        val number = shown + 1
        s.showCursor = !ownPointer
        s.onSize = { _, _ ->
            ui.post {
                if (stream !== s) return@post
                picture = true
                tries = 0
                fit()
                applyPointer()
                if (!hintDone && external == null && !onMonitor()) {
                    hintDone = true
                    hintShown = true
                    ui.postDelayed(hideHint, 6000)
                }
                refresh()
            }
        }
        s.onStatus = { _ -> ui.post { if (stream === s) refresh() } }
        s.onDropped = { ui.post { if (stream === s) { picture = false; tries++; refresh() } } }
        s.onGone = {
            ui.post {
                if (stream === s) {
                    flash(Ui.Notice(Ui.Tone.WARN, R.drawable.ic_monitor_off, "Screen $number was disconnected", "Back on the main screen."))
                    reconnect()
                }
            }
        }
        s.onEnded = {
            ui.post {
                if (stream === s) {
                    Toast.makeText(this, "Ended at ${names.getOrElse(machine) { "the computer" }}", Toast.LENGTH_LONG).show()
                    finish()
                }
            }
        }
        stream = s
        refresh()
        s.start(holder.surface)
    }

    /** Moves on to another of the computer's screens; the pointer enters it at [enterX]. */
    private fun showScreen(index: Int, enterX: Float): Boolean {
        if (index !in displays.indices || index == shown) return false
        shown = index
        px = enterX
        startStream()
        return true
    }

    private fun switchMachine(step: Int) {
        if (ips.size < 2) return
        machine = (machine + step + ips.size) % ips.size
        stream?.stop()
        stream = null
        picture = false
        displays = emptyList()
        hostPort = 0
        px = 0.5f
        py = 0.5f
        notice = null
        reconnect()
    }

    // ---- mouse ------------------------------------------------------------

    private fun send(json: String) {
        stream?.send(json)
    }

    private var hiddenPointer: PointerIcon? = null
    private var pointerBoxes = mutableListOf<View>()

    /** Mouse, touchpad and finger over [box], which holds the picture. */
    private fun listenForPointer(box: View) {
        box.setOnGenericMotionListener { v, ev -> onPointer(v, ev) }
        box.setOnTouchListener { v, ev -> onPointer(v, ev) }
        pointerBoxes.add(box)
        applyPointer()
    }

    /** Shows the device's own arrow over the picture, or hides it so only the computer's pointer is seen. */
    private fun applyPointer() {
        if (hiddenPointer == null) hiddenPointer = PointerIcon.getSystemIcon(this, PointerIcon.TYPE_NULL)
        // One pointer only: this device's arrow when the computer's is left out of the picture,
        // otherwise the computer's own. An older host cannot leave it out.
        val own = ownPointer && stream?.pointerInPicture == false
        for (b in pointerBoxes) b.pointerIcon = if (own) null else hiddenPointer
        placeArrow()
    }

    // ---- zoom, and the pointer drawn for the touchpad ------------------------

    /** The pointer for touchpad use, drawn here because a finger has no arrow of its own. The tip is the top left corner. */
    private class Arrow(c: Context) : View(c) {
        private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.WHITE }
        private val edge = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.BLACK; style = Paint.Style.STROKE; strokeJoin = Paint.Join.ROUND }
        private val shape = Path()
        override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
            val u = w / 12f
            edge.strokeWidth = u
            shape.rewind()
            shape.moveTo(u, u); shape.lineTo(u, 13 * u); shape.lineTo(4.2f * u, 10.2f * u); shape.lineTo(6.6f * u, 15.4f * u)
            shape.lineTo(8.6f * u, 14.5f * u); shape.lineTo(6.3f * u, 9.4f * u); shape.lineTo(10.6f * u, 9.4f * u); shape.close()
        }
        override fun onDraw(canvas: Canvas) {
            canvas.drawPath(shape, fill)
            canvas.drawPath(shape, edge)
        }
    }

    /**
     * Applies [zoom] to the picture on the phone and keeps it in the window: centred while it
     * is smaller than the window, and never showing an empty edge once it is larger.
     */
    private fun applyZoom(panX: Float = localVideo.translationX, panY: Float = localVideo.translationY) {
        val v = localVideo
        if (v.width == 0 || v.height == 0) return
        if (video !== v) zoom = 1f
        fun clamp(pan: Float, start: Int, size: Int, room: Int): Float {
            val shown = size * zoom
            return if (shown <= room) (room - shown) / 2 - start else pan.coerceIn(room - shown - start, -start.toFloat())
        }
        v.pivotX = 0f
        v.pivotY = 0f
        v.scaleX = zoom
        v.scaleY = zoom
        v.translationX = clamp(panX, v.left, v.width, videoBox.width)
        v.translationY = clamp(panY, v.top, v.height, videoBox.height)
        placeArrow()
        placeMap()
    }

    /**
     * The whole picture in small while it is zoomed, with the part in sight marked. Dragging
     * the mark moves the picture, which fingers on the picture itself cannot do: there they
     * point, click and scroll on the computer.
     */
    private inner class ZoomMap(c: Context) : View(c) {
        private val back = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xCC0A0B0D.toInt() }
        private val line = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Ui.MUTED; style = Paint.Style.STROKE; strokeWidth = dp(1).toFloat() }
        private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = (Ui.ACCENT and 0x00FFFFFF) or 0x55000000 }
        private val mark = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Ui.ACCENT; style = Paint.Style.STROKE; strokeWidth = dp(2).toFloat() }
        private val r = dp(6).toFloat()

        override fun onDraw(canvas: Canvas) {
            val v = localVideo
            if (v.width == 0 || v.height == 0) return
            val w = width.toFloat(); val h = height.toFloat()
            canvas.drawRoundRect(0f, 0f, w, h, r, r, back)
            canvas.drawRoundRect(0.5f, 0.5f, w - 0.5f, h - 0.5f, r, r, line)
            val shownW = v.width * zoom; val shownH = v.height * zoom
            val l = (-(v.left + v.translationX) / shownW).coerceIn(0f, 1f)
            val t = (-(v.top + v.translationY) / shownH).coerceIn(0f, 1f)
            val rr = ((videoBox.width - v.left - v.translationX) / shownW).coerceIn(0f, 1f)
            val b = ((videoBox.height - v.top - v.translationY) / shownH).coerceIn(0f, 1f)
            canvas.drawRoundRect(l * w, t * h, rr * w, b * h, r / 2, r / 2, fill)
            canvas.drawRoundRect(l * w + 1, t * h + 1, rr * w - 1, b * h - 1, r / 2, r / 2, mark)
        }

        @android.annotation.SuppressLint("ClickableViewAccessibility")
        override fun onTouchEvent(ev: MotionEvent): Boolean {
            when (ev.actionMasked) {
                MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE -> {
                    parent?.requestDisallowInterceptTouchEvent(true)
                    val v = localVideo
                    val fx = (ev.x / width).coerceIn(0f, 1f)
                    val fy = (ev.y / height).coerceIn(0f, 1f)
                    // Put the touched spot in the middle of the window.
                    applyZoom(videoBox.width / 2f - v.left - fx * v.width * zoom, videoBox.height / 2f - v.top - fy * v.height * zoom)
                }
            }
            return true
        }
    }

    /** Shows the map only while there is more picture than window, in the picture's shape. */
    private fun placeMap() {
        if (!::zoomMap.isInitialized) return
        val v = localVideo
        val wanted = zoom > 1f && external == null && video === v && v.width > 0 && v.height > 0
        zoomMap.visibility = if (wanted) View.VISIBLE else View.GONE
        if (!wanted) return
        val lp = zoomMap.layoutParams
        val long = dp(112)
        val w: Int; val h: Int
        if (v.width >= v.height) { w = long; h = (long * v.height / v.width).coerceAtLeast(dp(24)) }
        else { h = long; w = (long * v.width / v.height).coerceAtLeast(dp(24)) }
        if (lp.width != w || lp.height != h) { lp.width = w; lp.height = h; zoomMap.layoutParams = lp }
        zoomMap.invalidate()
    }

    /** Zooms to [to], keeping what is under ([fx], [fy]) there, moved by ([dx], [dy]). */
    private fun zoomAround(fx: Float, fy: Float, to: Float, dx: Float, dy: Float) {
        val v = localVideo
        val x = (fx - v.left - v.translationX) / zoom
        val y = (fy - v.top - v.translationY) / zoom
        zoom = if (to < 1.03f) 1f else to.coerceAtMost(MAX_ZOOM)
        applyZoom(fx + dx - v.left - x * zoom, fy + dy - v.top - y * zoom)
    }

    /** Where the pointer is in the window holding the picture, in pixels. */
    private fun pointerAt(): Pair<Float, Float> {
        val v = localVideo
        return v.left + v.translationX + px * v.width * zoom to v.top + v.translationY + py * v.height * zoom
    }

    /** Moves a zoomed picture along so that the pointer stays in sight. */
    private fun followPointer() {
        if (zoom > 1f) {
            val (x, y) = pointerAt()
            val edge = dp(48).toFloat()
            var panX = localVideo.translationX
            var panY = localVideo.translationY
            if (x < edge) panX += edge - x else if (x > videoBox.width - edge) panX -= x - (videoBox.width - edge)
            if (y < edge) panY += edge - y else if (y > videoBox.height - edge) panY -= y - (videoBox.height - edge)
            applyZoom(panX, panY)
        } else placeArrow()
    }

    private fun placeArrow() {
        if (!::arrow.isInitialized) return
        // Only when nothing else shows the pointer: the computer's own is left out of the picture.
        val wanted = touchpad && external == null && video === localVideo && picture && stream?.pointerInPicture == false
        arrow.visibility = if (wanted) View.VISIBLE else View.GONE
        if (!wanted) return
        val (x, y) = pointerAt()
        arrow.translationX = x - arrow.width / 12f
        arrow.translationY = y - arrow.width / 12f
    }

    private fun setTouchpad(on: Boolean) {
        touchpad = on
        prefs.edit().putBoolean("touchpad", on).apply()
        hintShown = true
        ui.removeCallbacks(hideHint)
        ui.postDelayed(hideHint, 6000)
        refresh()
    }

    private var edgeSide = 0
    private var edgePush = 0f
    private var edgeArmed = true
    private var pointerLogged = 0
    private var keysLogged = 0
    private var atTop = false

    private fun onPointer(box: View, ev: MotionEvent): Boolean {
        val v = video ?: return false
        if (v.parent !== box || v.width == 0 || v.height == 0) return false
        if (pointerLogged < 5) {
            pointerLogged++
            Log.i(TAG, "pointer event action=${ev.actionMasked} source=0x${Integer.toHexString(ev.source)} tool=${ev.getToolType(0)} relX=${ev.getAxisValue(MotionEvent.AXIS_RELATIVE_X)}")
        }
        // The picture on the phone may be zoomed and moved.
        val rx = (ev.x - v.left - v.translationX) / (v.width * v.scaleX)
        val ry = (ev.y - v.top - v.translationY) / (v.height * v.scaleY)
        if (ev.actionMasked == MotionEvent.ACTION_SCROLL) {
            val dx = ev.getAxisValue(MotionEvent.AXIS_HSCROLL) * SCROLL_PIXELS
            val dy = ev.getAxisValue(MotionEvent.AXIS_VSCROLL) * SCROLL_PIXELS
            send("""{"t":"s","dx":$dx,"dy":$dy}""")
            return true
        }
        if (ev.getToolType(0) != MotionEvent.TOOL_TYPE_MOUSE) return onFinger(box, ev, rx, ry)

        if (box === videoBox) watchTopEdge(ev)
        px = rx
        py = ry
        val held = ev.buttonState and (MotionEvent.BUTTON_PRIMARY or MotionEvent.BUTTON_SECONDARY or MotionEvent.BUTTON_TERTIARY)
        if (held == 0 && buttonsHeld == 0 && atEdge(ev, rx)) return true
        val x = if (buttonsHeld != 0) rx.coerceIn(-1f, 2f) else rx.coerceIn(0f, 1f)
        val y = if (buttonsHeld != 0) ry.coerceIn(-1f, 2f) else ry.coerceIn(0f, 1f)
        when (ev.actionMasked) {
            MotionEvent.ACTION_MOVE, MotionEvent.ACTION_HOVER_MOVE, MotionEvent.ACTION_HOVER_ENTER -> send("""{"t":"m","x":$x,"y":$y}""")
        }
        // Buttons, from whichever kind of event reports the change. Bit n is button n: left, right, middle.
        if (held != buttonsHeld) {
            for (b in 0..2) {
                val bit = 1 shl b
                if ((held xor buttonsHeld) and bit != 0) send("""{"t":"b","b":$b,"d":${held and bit != 0},"x":${rx.coerceIn(0f, 1f)},"y":${ry.coerceIn(0f, 1f)}}""")
            }
            buttonsHeld = held
        }
        return true
    }

    /**
     * The edge bar slides in when the mouse rests against the very top of
     * the window, and out again once it has moved well away from the bar.
     */
    private fun watchTopEdge(ev: MotionEvent) {
        val top = ev.y <= 1f
        if (top && !atTop && !edgeHover) ui.postDelayed(showEdge, 600)
        if (!top) {
            ui.removeCallbacks(showEdge)
            if (edgeHover && ev.y > dp(110)) { ui.removeCallbacks(hideEdge); hideEdge.run() }
        }
        atTop = top
    }

    /**
     * True if the pointer was pushed past a side of the picture and another
     * of the computer's screens is now shown. Past means onto the black bar
     * beside the picture, or still pushing after reaching the edge.
     */
    private fun atEdge(ev: MotionEvent, rx: Float): Boolean {
        val side = if (rx <= 0.002f) -1 else if (rx >= 0.998f) 1 else 0
        if (side == 0) {
            edgeSide = 0
            edgePush = 0f
            if (rx in 0.05f..0.95f) edgeArmed = true
            return false
        }
        if (side != edgeSide) { edgeSide = side; edgePush = 0f }
        var push = ev.getAxisValue(MotionEvent.AXIS_RELATIVE_X)
        for (i in 0 until ev.historySize) push += ev.getHistoricalAxisValue(MotionEvent.AXIS_RELATIVE_X, i)
        if (push * side > 0) edgePush += push * side
        val beyond = rx < -0.02f || rx > 1.02f
        if (!edgeArmed || (edgePush < EDGE_PUSH_COUNTS && !beyond)) return false
        if (!showScreen(shown + side, if (side > 0) 0f else 1f)) return false
        edgeArmed = false // the pointer is at the same edge of the new screen; it must leave it first
        edgePush = 0f
        return true
    }

    private var fingerDownAt = 0L
    private var fingerDownX = 0f
    private var fingerDownY = 0f
    private var fingerLastX = 0f
    private var fingerLastY = 0f
    private var fingerMoved = false
    private var fingerDragging = false
    private var twoFingers = false
    private var twoGesture = 0 // what two fingers turned out to be doing: 0 not known yet, 1 scrolling, 2 zooming
    private var twoStartX = 0f
    private var twoStartY = 0f
    private var twoStartSpan = 0f
    private var zoomStart = 1f
    private var lastTapAt = 0L
    private var scrollX = 0f
    private var scrollY = 0f

    private fun click(button: Int) {
        send("""{"t":"b","b":$button,"d":true,"x":$px,"y":$py}""")
        send("""{"t":"b","b":$button,"d":false,"x":$px,"y":$py}""")
    }

    /** A finger kept still on the picture is a right click. */
    private val longPress = Runnable {
        if (!fingerMoved && !twoFingers && !fingerDragging) {
            fingerMoved = true // the finger coming up is not a click as well
            videoBox.performHapticFeedback(android.view.HapticFeedbackConstants.LONG_PRESS)
            click(1)
        }
    }

    /**
     * Fingers on the picture. One finger is the pointer: where it touches, or
     * with the touchpad on, moved from where it was as on a laptop. A short
     * touch is a click, a second touch right after a tap holds the button
     * down for dragging, and a finger kept still is a right click. Two
     * fingers scroll, pinch to zoom the picture, or tap for a right click.
     */
    private fun onFinger(box: View, ev: MotionEvent, rx: Float, ry: Float): Boolean {
        val now = ev.eventTime
        fun centre(): Pair<Float, Float> {
            var x = 0f
            var y = 0f
            for (i in 0 until ev.pointerCount) { x += ev.getX(i); y += ev.getY(i) }
            return x / ev.pointerCount to y / ev.pointerCount
        }
        fun span() = Math.hypot((ev.getX(0) - ev.getX(1)).toDouble(), (ev.getY(0) - ev.getY(1)).toDouble()).toFloat()
        when (ev.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                // In full screen the handle is hidden; a touch at the top brings it back for a moment.
                if (full && box === videoBox && ev.y < dp(36)) {
                    handlePeek = true
                    applyChrome()
                    ui.removeCallbacks(hidePeek)
                    ui.postDelayed(hidePeek, 3000)
                }
                if (hintShown) { ui.removeCallbacks(hideHint); ui.postDelayed(hideHint, 1500) }
                fingerDownAt = now
                fingerDownX = ev.x
                fingerDownY = ev.y
                fingerLastX = ev.x
                fingerLastY = ev.y
                fingerMoved = false
                twoFingers = false
                if (!touchpad) {
                    px = rx.coerceIn(0f, 1f)
                    py = ry.coerceIn(0f, 1f)
                }
                send("""{"t":"m","x":$px,"y":$py}""")
                fingerDragging = now - lastTapAt < 350
                if (fingerDragging) send("""{"t":"b","b":0,"d":true,"x":$px,"y":$py}""")
                else ui.postDelayed(longPress, 550)
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                ui.removeCallbacks(longPress)
                twoFingers = true
                twoGesture = 0
                val (x, y) = centre()
                twoStartX = x
                twoStartY = y
                twoStartSpan = span()
                scrollX = x
                scrollY = y
            }
            MotionEvent.ACTION_MOVE -> {
                if (twoFingers) {
                    if (ev.pointerCount >= 2) {
                        val (x, y) = centre()
                        if (twoGesture == 0) {
                            // Fingers moving apart or together zoom; fingers moving side by side scroll.
                            // Only the picture on the phone itself can be zoomed.
                            if (box === videoBox && Math.abs(span() - twoStartSpan) > dp(24)) {
                                twoGesture = 2
                                twoStartSpan = span()
                                zoomStart = zoom
                            } else if (Math.hypot((x - twoStartX).toDouble(), (y - twoStartY).toDouble()) > dp(10)) twoGesture = 1
                        }
                        if (twoGesture == 1) {
                            val density = resources.displayMetrics.density
                            val dx = (x - scrollX) / density * 2
                            val dy = (y - scrollY) / density * 2
                            if (dx != 0f || dy != 0f) send("""{"t":"s","dx":$dx,"dy":$dy}""")
                        } else if (twoGesture == 2) {
                            zoomAround(scrollX, scrollY, zoomStart * span() / twoStartSpan, x - scrollX, y - scrollY)
                        }
                        scrollX = x
                        scrollY = y
                    }
                } else {
                    if (Math.hypot((ev.x - fingerDownX).toDouble(), (ev.y - fingerDownY).toDouble()) > dp(8)) {
                        if (!fingerMoved) {
                            // The touchpad does not jump by the distance it took to tell a slide from a tap.
                            fingerLastX = ev.x
                            fingerLastY = ev.y
                        }
                        fingerMoved = true
                        ui.removeCallbacks(longPress)
                    }
                    if (touchpad) {
                        if (fingerMoved || fingerDragging) {
                            val v = video ?: return true
                            px = (px + (ev.x - fingerLastX) * PAD_SPEED / (v.width * v.scaleX)).coerceIn(0f, 1f)
                            py = (py + (ev.y - fingerLastY) * PAD_SPEED / (v.height * v.scaleY)).coerceIn(0f, 1f)
                            fingerLastX = ev.x
                            fingerLastY = ev.y
                            send("""{"t":"m","x":$px,"y":$py}""")
                            if (box === videoBox) followPointer()
                        }
                    } else {
                        px = rx.coerceIn(0f, 1f)
                        py = ry.coerceIn(0f, 1f)
                        send("""{"t":"m","x":$px,"y":$py}""")
                    }
                }
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                ui.removeCallbacks(longPress)
                val quick = ev.actionMasked == MotionEvent.ACTION_UP && !fingerMoved && now - fingerDownAt < 350
                if (fingerDragging) {
                    fingerDragging = false
                    send("""{"t":"b","b":0,"d":false,"x":$px,"y":$py}""")
                } else if (quick && twoFingers && twoGesture == 0) {
                    click(1)
                } else if (quick && !twoFingers) {
                    click(0)
                    lastTapAt = now
                }
                twoFingers = false
            }
        }
        return true
    }

    // ---- the phone's own keyboard -------------------------------------------

    /**
     * What the phone's keyboard types into. It is never seen; it only gives
     * the keyboard something to be attached to, and passes on what is typed.
     */
    private inner class KeyInput(c: Context) : View(c) {
        init {
            isFocusable = true
            isFocusableInTouchMode = true
        }
        override fun onCheckIsTextEditor() = true
        override fun onCreateInputConnection(out: EditorInfo): InputConnection {
            // No suggestions and no word being built: each letter goes to the computer as it is typed.
            out.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            out.imeOptions = EditorInfo.IME_ACTION_NONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN
            return object : BaseInputConnection(this, false) {
                private var building = "" // a word the keyboard insists on composing, already typed on the computer

                /** Makes the computer's text end in [text] where it ended in [building]. */
                private fun retype(text: String) {
                    var same = 0
                    while (same < building.length && same < text.length && building[same] == text[same]) same++
                    repeat(building.codePointCount(same, building.length)) { tapKey(KeyEvent.KEYCODE_DEL) }
                    typeText(text.substring(same))
                }
                override fun setComposingText(text: CharSequence, newCursorPosition: Int): Boolean {
                    retype(text.toString())
                    building = text.toString()
                    return true
                }
                override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean {
                    retype(text.toString())
                    building = ""
                    return true
                }
                override fun finishComposingText(): Boolean {
                    building = ""
                    return true
                }
                override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
                    repeat(beforeLength) { tapKey(KeyEvent.KEYCODE_DEL) }
                    repeat(afterLength) { tapKey(KeyEvent.KEYCODE_FORWARD_DEL) }
                    return true
                }
                override fun sendKeyEvent(event: KeyEvent): Boolean {
                    // Backspace, Enter and whatever else the keyboard sends as a key.
                    if (event.action == KeyEvent.ACTION_DOWN) tapKey(event.keyCode, event.metaState)
                    return true
                }
            }
        }
    }

    private fun showKeys(on: Boolean) {
        val keyboard = getSystemService(InputMethodManager::class.java)
        if (on) {
            keyInput.requestFocus()
            keyboard.showSoftInput(keyInput, 0)
        } else {
            keyboard.hideSoftInputFromWindow(root.windowToken, 0)
            root.requestFocus()
        }
    }

    private fun toggleSticky(bits: Int) {
        sticky = sticky xor bits
        for ((bit, key) in stickyKeys) key.setTextColor(if (sticky and bit != 0) Ui.ACCENT else Ui.TEXT)
    }

    private fun clearSticky() {
        if (sticky != 0) toggleSticky(sticky)
    }

    /** A key pressed and let go, with the modifiers waiting in the key row held around it. */
    private fun tapKey(code: Int, meta: Int = 0) {
        val held = STICKY.filter { sticky and it.second != 0 }
        val all = meta or sticky
        for ((key, _) in held) send("""{"t":"k","c":$key,"d":true,"m":$all}""")
        send("""{"t":"k","c":$code,"d":true,"m":$all}""")
        send("""{"t":"k","c":$code,"d":false,"m":$all}""")
        for ((key, _) in held.reversed()) send("""{"t":"k","c":$key,"d":false,"m":0}""")
        ui.post { clearSticky() }
    }

    /** Text from the phone's keyboard. With a modifier waiting it is a shortcut, so it goes as keys. */
    private fun typeText(text: String) {
        if (text.isEmpty()) return
        if (sticky == 0 && '\n' !in text) {
            send("""{"t":"u","s":${JSONObject.quote(text)}}""")
            return
        }
        val keys = android.view.KeyCharacterMap.load(android.view.KeyCharacterMap.VIRTUAL_KEYBOARD)
        for (ch in text) {
            if (ch == '\n') { tapKey(KeyEvent.KEYCODE_ENTER); continue }
            val down = if (sticky != 0) keys.getEvents(charArrayOf(ch))?.lastOrNull { it.action == KeyEvent.ACTION_DOWN } else null
            if (down != null) tapKey(down.keyCode, down.metaState)
            else send("""{"t":"u","s":${JSONObject.quote(ch.toString())}}""")
        }
    }

    // ---- keyboard ---------------------------------------------------------

    private val showHeld = Runnable { sheetHeld = true; applySheet() }

    /** The list of shortcuts appears while Ctrl+Alt is held by itself, and goes when it is let go or used. */
    private fun watchHold(ev: KeyEvent) {
        val modifier = ev.keyCode in MODIFIERS
        // The state of an event for a modifier being released no longer includes it.
        val both = ev.isCtrlPressed && (ev.isAltPressed || ev.isMetaPressed)
        if (both && modifier && ev.action == KeyEvent.ACTION_DOWN) {
            if (!holdArmed) {
                holdArmed = true
                ui.postDelayed(showHeld, 500)
            }
            return
        }
        holdArmed = false
        ui.removeCallbacks(showHeld)
        if (sheetHeld) {
            sheetHeld = false
            applySheet()
        }
    }

    override fun dispatchKeyEvent(ev: KeyEvent): Boolean = handleKey(ev) { super.dispatchKeyEvent(it) }

    /** Keys from either window. [system] is what the window does with a key that is not for the computer. */
    private fun handleKey(ev: KeyEvent, system: (KeyEvent) -> Boolean): Boolean {
        when (ev.keyCode) {
            KeyEvent.KEYCODE_BACK -> {
                // A right click must not count as Back.
                if (ev.isFromSource(InputDevice.SOURCE_MOUSE)) return true
                // Back closes whatever is open before it leaves the computer.
                if (drawerOpen || settingsOpen || sheetPinned) {
                    if (ev.action == KeyEvent.ACTION_UP) {
                        drawerOpen = false
                        settingsOpen = false
                        sheetPinned = false
                        applyChrome()
                        applySheet()
                    }
                    return true
                }
                return system(ev)
            }
            KeyEvent.KEYCODE_VOLUME_UP, KeyEvent.KEYCODE_VOLUME_DOWN, KeyEvent.KEYCODE_VOLUME_MUTE,
            KeyEvent.KEYCODE_POWER -> return system(ev)
        }
        watchHold(ev)
        // The app's own shortcuts: Ctrl together with Alt, or with the key beside it. Keyboards
        // disagree on which of the two is Alt (a keyboard in Mac mode reports its Alt key as
        // the ⌘/Windows key).
        if (ev.isCtrlPressed && (ev.isAltPressed || ev.isMetaPressed)) {
            val action: (() -> Unit)? = when (ev.keyCode) {
                KeyEvent.KEYCODE_DPAD_LEFT -> { { showScreen(shown - 1, 1f) } }
                KeyEvent.KEYCODE_DPAD_RIGHT -> { { showScreen(shown + 1, 0f) } }
                KeyEvent.KEYCODE_DPAD_UP -> { { switchMachine(-1) } }
                KeyEvent.KEYCODE_DPAD_DOWN -> { { switchMachine(1) } }
                KeyEvent.KEYCODE_F -> { { setFull(!full) } }
                KeyEvent.KEYCODE_N -> { { fitMonitor() } }
                KeyEvent.KEYCODE_SLASH -> { { sheetPinned = !sheetPinned; applySheet() } }
                KeyEvent.KEYCODE_Q -> { { finish() } }
                else -> null
            }
            if (action != null) {
                if (ev.action == KeyEvent.ACTION_DOWN && ev.repeatCount == 0) {
                    Log.i(TAG, "shortcut: key ${ev.keyCode} meta=0x${Integer.toHexString(ev.metaState)}")
                    action()
                }
                return true
            }
        }
        if (ev.action == KeyEvent.ACTION_DOWN && ev.repeatCount == 0 && keysLogged < 12 && ev.metaState != 0) {
            keysLogged++ // which modifiers this keyboard really sends
            Log.i(TAG, "key ${ev.keyCode} meta=0x${Integer.toHexString(ev.metaState)} device=${ev.device?.name}")
        }
        if (ev.action == KeyEvent.ACTION_DOWN || ev.action == KeyEvent.ACTION_UP) {
            var code = ev.keyCode
            var meta = ev.metaState
            if (swapKeys) {
                // Android keeps many ⌘ (Meta) shortcuts for itself, so Ctrl stands in for ⌘.
                code = when (code) {
                    KeyEvent.KEYCODE_CTRL_LEFT -> KeyEvent.KEYCODE_META_LEFT
                    KeyEvent.KEYCODE_CTRL_RIGHT -> KeyEvent.KEYCODE_META_RIGHT
                    KeyEvent.KEYCODE_META_LEFT -> KeyEvent.KEYCODE_CTRL_LEFT
                    KeyEvent.KEYCODE_META_RIGHT -> KeyEvent.KEYCODE_CTRL_RIGHT
                    else -> code
                }
                val ctrl = meta and KeyEvent.META_CTRL_MASK
                val cmd = meta and KeyEvent.META_META_MASK
                meta = (meta and (KeyEvent.META_CTRL_MASK or KeyEvent.META_META_MASK).inv()) or (ctrl shl 4) or (cmd shr 4)
            }
            send("""{"t":"k","c":$code,"d":${ev.action == KeyEvent.ACTION_DOWN},"m":$meta}""")
        }
        return true
    }

    private fun dp(v: Int) = Ui.dp(this, v)

    companion object {
        const val EXTRA_NAMES = "names"
        const val EXTRA_IPS = "ips"
        const val EXTRA_OS = "os"
        const val EXTRA_PATHS = "paths"
        const val EXTRA_SCREENS = "screens"
        const val EXTRA_INDEX = "index"
        private const val TAG = "unafk"
        private const val HOST_PORT = 47800L
        private const val EDGE_PUSH_COUNTS = 150f // how much further the mouse must be pushed at a side edge to change screen
        private const val SCROLL_PIXELS = 40f
        private const val MAX_ZOOM = 6f
        private const val PAD_SPEED = 1.3f // how far the pointer goes for a finger's travel on the touchpad
        // The key row's modifiers: the key to hold, and its bits in a key's meta state.
        private val STICKY = listOf(
            KeyEvent.KEYCODE_CTRL_LEFT to (KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON),
            KeyEvent.KEYCODE_ALT_LEFT to (KeyEvent.META_ALT_ON or KeyEvent.META_ALT_LEFT_ON),
            KeyEvent.KEYCODE_META_LEFT to (KeyEvent.META_META_ON or KeyEvent.META_META_LEFT_ON),
        )
        private const val MATCH = FrameLayout.LayoutParams.MATCH_PARENT
        private const val WRAP = FrameLayout.LayoutParams.WRAP_CONTENT
        private val MODIFIERS = setOf(
            KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_CTRL_RIGHT, KeyEvent.KEYCODE_ALT_LEFT,
            KeyEvent.KEYCODE_ALT_RIGHT, KeyEvent.KEYCODE_META_LEFT, KeyEvent.KEYCODE_META_RIGHT,
        )
    }
}
