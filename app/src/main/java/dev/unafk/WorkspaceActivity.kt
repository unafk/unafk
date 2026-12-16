package dev.unafk

import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.util.Log
import android.view.Gravity
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.Surface
import android.view.View
import android.widget.LinearLayout
import android.widget.TextView
import com.meta.spatial.core.Entity
import com.meta.spatial.core.Pose
import com.meta.spatial.core.Quaternion
import com.meta.spatial.core.Query
import com.meta.spatial.core.SpatialFeature
import com.meta.spatial.core.SystemBase
import com.meta.spatial.core.Vector3
import com.meta.spatial.runtime.ButtonBits
import com.meta.spatial.runtime.HitInfo
import com.meta.spatial.runtime.InputListener
import com.meta.spatial.runtime.PanelSceneObject
import com.meta.spatial.runtime.ReferenceSpace
import com.meta.spatial.runtime.SceneObject
import com.meta.spatial.toolkit.AppSystemActivity
import com.meta.spatial.toolkit.Controller
import com.meta.spatial.toolkit.ControllerType
import com.meta.spatial.toolkit.CylinderShapeOptions
import com.meta.spatial.toolkit.DpPerMeterDisplayOptions
import com.meta.spatial.toolkit.MediaPanelRenderOptions
import com.meta.spatial.toolkit.MediaPanelSettings
import com.meta.spatial.toolkit.Panel
import com.meta.spatial.toolkit.PixelDisplayOptions
import com.meta.spatial.toolkit.QuadShapeOptions
import com.meta.spatial.toolkit.Scale
import com.meta.spatial.toolkit.SceneObjectSystem
import com.meta.spatial.toolkit.Transform
import com.meta.spatial.toolkit.UIPanelSettings
import com.meta.spatial.toolkit.VideoSurfacePanelRegistration
import com.meta.spatial.toolkit.ViewPanelRegistration
import com.meta.spatial.vr.VRFeature
import org.json.JSONArray
import org.json.JSONObject
import tsbridge.Tsbridge
import java.io.File
import java.net.Socket
import kotlin.concurrent.thread
import kotlin.math.atan
import kotlin.math.atan2
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.sin

/**
 * The immersive workspace. The user connects to computers from a small panel,
 * and each of a computer's screens becomes a panel that can be carried
 * anywhere in the room. "Focus" on a screen brings that computer forward as a
 * curved wall around the user, its screens side by side; leaving focus puts
 * them back where they were.
 *
 * Computers that take SSH can also be opened as a terminal panel, carried
 * like a screen. Computers without the host (terminal only) are listed too.
 *
 * Unlike the 2D windows, which Horizon OS places, this is a full immersive
 * app, so it does all the placing itself.
 */
class WorkspaceActivity : AppSystemActivity() {
    /** Something the user can pick up and put somewhere else. */
    private abstract class Placed(val key: String) {
        var pos = Vector3(0f, 1.2f, 1.5f)
        var yaw = 0f // degrees; 0 looks along +z
        var width = 1f // metres
        abstract fun apply()
        open val movable: Boolean get() = true
    }

    private class Machine(val name: String, val ip: String, val port: Int, val tunnel: Long, val relayed: Boolean, var displays: List<JSONObject>) {
        var ssh = false // SSH answers too: a terminal can be opened on it
        val screens = mutableListOf<Screen>()
        var connected = false
        var slot = 0
        var audioGeneration = 0
        val color: Int get() = colorOf(name)
    }

    private inner class Screen(val machine: Machine, val index: Int, val stream: ScreenStream, val pixelW: Int, val pixelH: Int) :
        Placed("place:${machine.name}:$index") {
        var entity: Entity? = null
        var bar: Entity? = null
        var barButton: TextView? = null
        var panel: PanelSceneObject? = null
        var surface: Surface? = null
        var lastX = -1f
        var lastY = -1f
        var centre = Vector3(0f, 1.2f, 1.5f) // where its middle is in the room right now
        val aspect: Float get() = pixelW.toFloat() / pixelH
        override val movable: Boolean get() = focus != machine
        override fun apply() {
            if (focus == machine) return
            centre = pos
            entity?.setComponents(Transform(Pose(pos, Quaternion(0f, yaw, 0f))), Scale(Vector3(width / BASE_WIDTH, width / BASE_WIDTH, 1f)))
            bar?.setComponent(Transform(Pose(Vector3(pos.x, pos.y - width / aspect / 2 - BAR_GAP - BAR_H / 2, pos.z), Quaternion(0f, yaw, 0f))))
        }
    }

    /** A terminal on a computer, on its own panel with a small bar below it. */
    private inner class Term(val name: String, val ip: String) : Placed("place:term:$name") {
        var entity: Entity? = null
        var bar: Entity? = null
        var view: SshTerminalView? = null
        override fun apply() {
            entity?.setComponents(Transform(Pose(pos, Quaternion(0f, yaw, 0f))), Scale(Vector3(width / TERM_W, width / TERM_W, 1f)))
            val h = width * TERM_H / TERM_W
            bar?.setComponent(Transform(Pose(Vector3(pos.x, pos.y - h / 2 - BAR_GAP - BAR_H / 2, pos.z), Quaternion(0f, yaw, 0f))))
        }
    }

    private val sshOnly = mutableListOf<Pair<String, String>>() // computers without the host that take SSH; main thread only
    private val terms = LinkedHashMap<String, Term>() // open terminals by computer name; main thread only
    private var keyboardTerm: Term? = null // the terminal the pointer was last on, if more recent than a screen

    private var handsOn = true // whether tracked hands may point at, click on and move screens

    /** True when the thing pointing is a tracked hand that should be ignored on screens. */
    private fun ignoredHand(source: Entity): Boolean =
        !handsOn && runCatching { source.getComponent<Controller>().type == ControllerType.HAND }.getOrDefault(false)

    private class Hover(val target: Placed, val at: Long)
    private class Grab(val target: Placed, var local: Vector3)

    private val machines = mutableListOf<Machine>() // main thread only
    private val hovers = HashMap<Long, Hover>() // by controller entity
    private val grabs = HashMap<Long, Grab>()
    private var focus: Machine? = null // the computer shown curved around the user, if any
    private var keyboardTo: Machine? = null // the computer the pointer was last on
    private var anchor: Pose? = null // where the user was when the default arrangement was made
    private var rows: LinearLayout? = null
    private var controlEntity: Entity? = null
    private var nextPanelId = 7000
    private var lastFrame = 0L
    @Volatile private var sceneReady = false
    @Volatile private var alive = false
    @Volatile private var started = false
    private val prefs by lazy { getSharedPreferences("workspace", Context.MODE_PRIVATE) }

    private val control = object : Placed("place:panel") {
        override fun apply() {
            controlEntity?.setComponent(Transform(Pose(pos, Quaternion(0f, yaw, 0f))))
        }
    }

    override fun registerFeatures(): List<SpatialFeature> = listOf(VRFeature(this))

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        alive = true
        handsOn = prefs.getBoolean("hands", true)
        systemManager.registerSystem(object : SystemBase() {
            override fun execute() = runCatching { carry() }.onFailure { Log.e(TAG, "workspace: carry failed", it) }.let {}
        })
        thread(name = "workspace-discover") { discover() }
    }

    override fun onSceneReady() {
        super.onSceneReady()
        scene.setReferenceSpace(ReferenceSpace.LOCAL_FLOOR)
        scene.enablePassthrough(true)
        scene.setLightingEnvironment(
            ambientColor = Vector3(1f),
            sunColor = Vector3(0f),
            sunDirection = -Vector3(1f, 3f, 2f),
        )
        sceneReady = true
    }

    // Streams only run while the headset is worn: stopped when the session
    // goes away, restarted on the same surfaces when it comes back.
    override fun onStart() {
        super.onStart()
        started = true
        for (m in machines) {
            for (s in m.screens) s.surface?.let { s.stream.start(it) }
            if (m.connected) playAudio(m)
        }
    }

    override fun onStop() {
        super.onStop()
        started = false
        for (m in machines) {
            m.audioGeneration++
            for (s in m.screens) s.stream.stop()
        }
    }

    override fun onSpatialShutdown() {
        alive = false
        for (t in terms.values) t.view?.destroy()
        for (m in machines) {
            for (s in m.screens) s.stream.stop()
            if (m.tunnel != 0L) runCatching { Tsbridge.closeTunnel(m.tunnel) }
        }
        super.onSpatialShutdown()
    }

    // ---- finding computers -------------------------------------------------

    /** Asks every online tailnet device for its display list; the ones that answer run a host. */
    private fun discover() {
        try {
            Tsbridge.start(File(filesDir, "tailscale").absolutePath, "headset") // no-op if already running
            var status = JSONObject(Tsbridge.statusJSON())
            while (alive && status.optString("state") != "Running") {
                Thread.sleep(500)
                status = JSONObject(Tsbridge.statusJSON())
            }
            val devices = status.optJSONArray("devices") ?: JSONArray()
            val known = synchronized(machines) { machines.map { it.ip }.toSet() }
            val found = java.util.Collections.synchronizedList(mutableListOf<Machine>())
            val sshFound = java.util.Collections.synchronizedList(mutableListOf<Pair<String, String>>())
            (0 until devices.length()).map { devices.getJSONObject(it) }
                .filter { it.optBoolean("online") && it.optString("ip") !in known }
                .map { d ->
                    thread(name = "probe-${d.optString("name")}") {
                        val ip = d.optString("ip")
                        val ssh = d.optBoolean("ssh") || runCatching { Tsbridge.probe(ip, SshSession.SSH_PORT, 3000) }.getOrDefault(false)
                        var tunnel = 0L
                        try {
                            tunnel = Tsbridge.openTunnel(ip, HOST_PORT)
                            val displays = fetchDisplays(tunnel.toInt())
                            val relayed = Tsbridge.pathTo(ip).startsWith("relay")
                            found.add(Machine(d.optString("name"), ip, tunnel.toInt(), tunnel, relayed, displays).also { it.ssh = ssh })
                        } catch (e: Exception) {
                            if (tunnel != 0L) runCatching { Tsbridge.closeTunnel(tunnel) }
                            if (ssh) sshFound.add(d.optString("name") to ip)
                        }
                    }
                }.forEach { it.join() }
            Log.i(TAG, "workspace: hosts found: ${found.map { it.name }}, terminal only: ${sshFound.map { it.first }}")
            while (alive && !sceneReady) Thread.sleep(100)
            if (!alive) return
            runOnUiThread {
                synchronized(machines) { machines.addAll(found.sortedBy { it.name.lowercase() }) }
                val hosts = machines.map { it.name }.toSet()
                sshOnly.removeAll { it.first in hosts }
                for (c in sshFound) if (sshOnly.none { it.first == c.first } && c.first !in hosts) sshOnly.add(c)
                sshOnly.sortBy { it.first.lowercase() }
                showControlPanel()
                refreshRows()
                // Computers that were connected last time come straight back.
                val before = prefs.getStringSet("connected", emptySet()) ?: emptySet()
                for (m in found) if (m.name in before) connect(m)
            }
        } catch (e: Exception) {
            Log.e(TAG, "workspace: discovery failed", e)
        }
    }

    private fun fetchDisplays(port: Int): List<JSONObject> = Socket("127.0.0.1", port).use { s ->
        s.soTimeout = 6000
        s.getOutputStream().write("{\"cmd\":\"displays\"}\n".toByteArray())
        val list = JSONObject(ScreenStream.readLine(s.getInputStream())).getJSONArray("displays")
        (0 until list.length()).map { list.getJSONObject(it) }
            .sortedWith(compareBy({ it.optDouble("x") }, { it.optDouble("y") }))
    }

    // ---- the Computers panel -----------------------------------------------

    private fun showControlPanel() {
        if (controlEntity != null) return
        val id = nextPanelId++
        registerPanel(
            ViewPanelRegistration(
                id,
                { _, context -> controlView(context) },
                { UIPanelSettings(shape = QuadShapeOptions(width = CONTROL_W, height = CONTROL_H), display = DpPerMeterDisplayOptions(dpPerMeter = DP_PER_METER)) },
            )
        )
        placeControlDefault() // always starts within reach; see followPanel
        controlEntity = Entity.create(Panel(id), Transform(Pose(control.pos, Quaternion(0f, control.yaw, 0f))))
        trackHover(controlEntity!!, control)
    }

    private fun controlView(context: Context): View {
        val root = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            background = rounded(Color.rgb(13, 15, 19), 22f, Color.rgb(74, 80, 90))
            setPadding(dp(18), dp(14), dp(18), dp(12))
        }
        root.addView(label(context, "Computers", 20f, Color.WHITE, bold = true))
        root.addView(label(context, "Connect adds a computer's screens, Terminal a terminal on it. Hold grip on a screen or its bar to move it; thumbstick while holding: up/down nearer or farther, left/right smaller or bigger. Keyboard: Ctrl+Alt+C brings this panel, Ctrl+Alt+Q exits.", 10.5f, GREY))
        val list = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
        rows = list
        root.addView(list, LinearLayout.LayoutParams(MATCH, 0, 1f))
        val foot = LinearLayout(context).apply { orientation = LinearLayout.HORIZONTAL }
        foot.addView(pill(context, "Arrange all", GREY, filled = false) { arrangeAll() }, LinearLayout.LayoutParams(0, dp(34), 1f).apply { marginEnd = dp(6) })
        foot.addView(pill(context, "Refresh", GREY, filled = false) { thread(name = "workspace-discover") { discover() } }, LinearLayout.LayoutParams(0, dp(34), 1f).apply { marginEnd = dp(6) })
        foot.addView(pill(context, "Exit workspace", GREY, filled = false) { finish() }, LinearLayout.LayoutParams(0, dp(34), 1f))
        root.addView(foot)
        // With hands off, a hand resting near a screen or reaching for the
        // keyboard can't click or move anything on the computers. Hands still
        // work on this panel and on the bars, so the switch can be turned back.
        lateinit var hands: TextView
        fun handsLabel() = if (handsOn) "Hand tracking on screens: on" else "Hand tracking on screens: off"
        hands = pill(context, handsLabel(), GREY, filled = false) {
            handsOn = !handsOn
            prefs.edit().putBoolean("hands", handsOn).apply()
            hands.text = handsLabel()
            Log.i(TAG, "workspace: hands on screens ${if (handsOn) "on" else "off"}")
        }
        root.addView(hands, LinearLayout.LayoutParams(MATCH, dp(34)).apply { topMargin = dp(6) })
        refreshRows()
        return root
    }

    private fun refreshRows() {
        val list = rows ?: return
        list.removeAllViews()
        if (machines.isEmpty() && sshOnly.isEmpty()) {
            list.addView(label(list.context, "No computer answered. Start unafk host on a computer, or turn on SSH, then Refresh.", 13f, GREY))
            return
        }
        for (m in machines) {
            val row = LinearLayout(list.context).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                background = rounded(Color.rgb(25, 28, 34), 12f)
                setPadding(dp(12), 0, dp(8), 0)
            }
            row.addView(View(list.context).apply { background = rounded(m.color, 99f) }, LinearLayout.LayoutParams(dp(12), dp(12)).apply { marginEnd = dp(10) })
            val n = m.displays.size
            row.addView(label(list.context, "${m.name}\n$n screen${if (n == 1) "" else "s"}", 13f, Color.WHITE), LinearLayout.LayoutParams(0, WRAP, 1f))
            if (m.ssh) row.addView(terminalPill(list.context, m.name, m.ip, m.color), LinearLayout.LayoutParams(dp(84), dp(32)).apply { marginEnd = dp(6) })
            row.addView(
                pill(list.context, if (m.connected) "Disconnect" else "Connect", m.color, filled = m.connected) { if (m.connected) disconnect(m) else connect(m) },
                LinearLayout.LayoutParams(dp(112), dp(32)),
            )
            list.addView(row, LinearLayout.LayoutParams(MATCH, dp(50)).apply { topMargin = dp(8) })
        }
        for ((name, ip) in sshOnly) {
            val row = LinearLayout(list.context).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                background = rounded(Color.rgb(25, 28, 34), 12f)
                setPadding(dp(12), 0, dp(8), 0)
            }
            val color = colorOf(name)
            row.addView(View(list.context).apply { background = rounded(color, 99f) }, LinearLayout.LayoutParams(dp(12), dp(12)).apply { marginEnd = dp(10) })
            row.addView(label(list.context, "$name\nterminal only", 13f, Color.WHITE), LinearLayout.LayoutParams(0, WRAP, 1f))
            row.addView(terminalPill(list.context, name, ip, color), LinearLayout.LayoutParams(dp(112), dp(32)))
            list.addView(row, LinearLayout.LayoutParams(MATCH, dp(50)).apply { topMargin = dp(8) })
        }
    }

    private fun terminalPill(context: Context, name: String, ip: String, color: Int): TextView {
        val open = name in terms
        return pill(context, if (open) "Close terminal" else "Terminal", color, filled = open) {
            if (name in terms) closeTerminal(name) else openTerminal(name, ip)
        }.apply { if (open) textSize = 11f }
    }

    // ---- terminals ---------------------------------------------------------

    private fun openTerminal(name: String, ip: String) {
        if (name in terms) return
        val t = Term(name, ip)
        terms[name] = t
        val id = nextPanelId++
        registerPanel(
            ViewPanelRegistration(
                id,
                { _, context ->
                    SshTerminalView(context, name, ip).also { v ->
                        t.view = v
                        v.start()
                    }
                },
                { UIPanelSettings(shape = QuadShapeOptions(width = TERM_W, height = TERM_H), display = DpPerMeterDisplayOptions(dpPerMeter = TERM_DP_PER_METER)) },
            )
        )
        if (!restore(t)) placeTerminal(t)
        t.entity = Entity.create(Panel(id), Transform(Pose(t.pos, Quaternion(0f, t.yaw, 0f))))
        trackHover(t.entity!!, t)
        systemManager.findSystem<SceneObjectSystem>().getSceneObject(t.entity!!)?.thenAccept { sceneObject ->
            sceneObject.addInputListener(object : InputListener {
                override fun onInput(receiver: SceneObject, hitInfo: HitInfo, sourceOfInput: Entity, changed: Int, clicked: Int, downTime: Long): Boolean {
                    keyboardTerm = t
                    return false
                }
            })
        }

        val barId = nextPanelId++
        registerPanel(
            ViewPanelRegistration(
                barId,
                { _, context -> termBarView(context, t) },
                { UIPanelSettings(shape = QuadShapeOptions(width = BAR_W, height = BAR_H), display = DpPerMeterDisplayOptions(dpPerMeter = DP_PER_METER)) },
            )
        )
        t.bar = Entity.create(Panel(barId), Transform(Pose(t.pos, Quaternion(0f, t.yaw, 0f))))
        trackHover(t.bar!!, t)
        t.apply()
        keyboardTerm = t
        Log.i(TAG, "workspace: terminal on $name")
        refreshRows()
    }

    private fun closeTerminal(name: String) {
        val t = terms.remove(name) ?: return
        t.view?.destroy()
        runCatching { t.entity?.destroy() }
        runCatching { t.bar?.destroy() }
        hovers.values.removeAll { it.target === t }
        grabs.values.removeAll { it.target === t }
        if (keyboardTerm === t) keyboardTerm = null
        refreshRows()
    }

    private fun termBarView(context: Context, t: Term): View {
        val color = colorOf(t.name)
        val row = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = rounded(Color.rgb(13, 15, 19), 99f, Color.rgb(74, 80, 90))
            setPadding(dp(14), 0, dp(6), 0)
        }
        row.addView(View(context).apply { background = rounded(color, 99f) }, LinearLayout.LayoutParams(dp(11), dp(11)).apply { marginEnd = dp(9) })
        row.addView(label(context, "${t.name} · terminal", 13f, Color.WHITE).apply { maxLines = 1 }, LinearLayout.LayoutParams(0, WRAP, 1f))
        row.addView(pill(context, "Close", color, filled = true) { closeTerminal(t.name) }, LinearLayout.LayoutParams(dp(96), dp(30)))
        return row
    }

    /** A new terminal goes in front of the user, a little below eye level. */
    private fun placeTerminal(t: Term) {
        val at = head()
        t.yaw = yawOf(at.q)
        t.width = TERM_DEFAULT_WIDTH
        t.pos = onArc(at.t, t.yaw, 1.1f, at.t.y - 0.1f)
    }

    // ---- connecting --------------------------------------------------------

    private fun connect(m: Machine) {
        if (m.connected) return
        m.connected = true
        refreshRows()
        thread(name = "connect-${m.name}") {
            // The screens may have changed since the computer was found.
            runCatching { fetchDisplays(m.port) }.onSuccess { m.displays = it }
            runOnUiThread {
                if (!m.connected || m.screens.isNotEmpty()) return@runOnUiThread
                val used = machines.filter { it.connected && it !== m }.map { it.slot }.toSet()
                m.slot = (0..machines.size).first { it !in used }
                val total = machines.filter { it.connected }.sumOf { it.displays.size }
                val want = if (m.relayed) 720 else if (total <= 4) 1440 else 1080
                for ((i, d) in m.displays.withIndex()) addScreen(m, i, d, want)
                for (s in m.screens) if (!restore(s)) placeDefault(s)
                for (s in m.screens) s.apply()
                keyboardTo = m
                playAudio(m)
                saveConnected()
                refreshRows()
            }
        }
    }

    private fun disconnect(m: Machine) {
        if (focus == m) leaveFocus()
        m.connected = false
        m.audioGeneration++
        for (s in m.screens) {
            s.stream.stop()
            runCatching { s.entity?.destroy() }
            runCatching { s.bar?.destroy() }
        }
        hovers.values.removeAll { it.target in m.screens }
        grabs.values.removeAll { it.target in m.screens }
        m.screens.clear()
        if (keyboardTo == m) keyboardTo = machines.firstOrNull { it.connected }
        if (mouseOn?.machine == m) mouseOn = null
        saveConnected()
        refreshRows()
    }

    private fun saveConnected() {
        prefs.edit().putStringSet("connected", machines.filter { it.connected }.map { it.name }.toSet()).apply()
    }

    private fun playAudio(m: Machine) {
        if (m.relayed) return
        val mine = ++m.audioGeneration
        thread(name = "audio-${m.name}") { HostAudio.play(m.port) { alive && started && m.audioGeneration == mine } }
    }

    private fun addScreen(m: Machine, index: Int, d: JSONObject, want: Int) {
        // The stream comes at the host's aspect ratio, capped at the height we ask for.
        val srcW = d.optInt("w", 1920).coerceAtLeast(2)
        val srcH = d.optInt("h", 1080).coerceAtLeast(2)
        val pixelH = minOf(want, srcH) and 1.inv()
        val pixelW = (srcW * pixelH / srcH) and 1.inv()
        val kbps = if (m.relayed) 2000 else if (want >= 1440) 16000 else 10000

        val stream = ScreenStream(d.getLong("id"), { m.port }, { want }, { kbps })
        val screen = Screen(m, index, stream, pixelW, pixelH)
        stream.onStatus = { text -> if (text != null) Log.i(TAG, "workspace: ${m.name}/${stream.displayId}: $text") }
        m.screens.add(screen)

        val id = nextPanelId++
        registerPanel(
            VideoSurfacePanelRegistration(
                id,
                surfaceConsumer = { _, surface ->
                    if (screen.surface !== surface) {
                        screen.stream.stop()
                        screen.surface = surface
                        if (started && m.connected) stream.start(surface)
                    }
                },
                settingsCreator = { videoSettings(screen, curved = false) },
            )
        )
        val entity = Entity.create(Panel(id), Transform(Pose(screen.pos, Quaternion(0f, screen.yaw, 0f))))
        screen.entity = entity
        systemManager.findSystem<SceneObjectSystem>().getSceneObject(entity)?.thenAccept { sceneObject ->
            screen.panel = sceneObject as? PanelSceneObject
            sceneObject.addInputListener(pointerOn(screen))
        }

        val barId = nextPanelId++
        registerPanel(
            ViewPanelRegistration(
                barId,
                { _, context -> barView(context, screen) },
                { UIPanelSettings(shape = QuadShapeOptions(width = BAR_W, height = BAR_H), display = DpPerMeterDisplayOptions(dpPerMeter = DP_PER_METER)) },
            )
        )
        screen.bar = Entity.create(Panel(barId), Transform(Pose(screen.pos, Quaternion(0f, screen.yaw, 0f))))
        trackHover(screen.bar!!, screen)
        Log.i(TAG, "workspace: ${m.name} display ${stream.displayId} as ${pixelW}x$pixelH")
    }

    private fun videoSettings(s: Screen, curved: Boolean) = MediaPanelSettings(
        shape = if (curved) {
            CylinderShapeOptions(radius = FOCUS_RADIUS, width = FOCUS_WIDTH, height = FOCUS_WIDTH / s.aspect)
        } else {
            QuadShapeOptions(width = BASE_WIDTH, height = BASE_WIDTH / s.aspect)
        },
        display = PixelDisplayOptions(width = s.pixelW, height = s.pixelH),
        rendering = MediaPanelRenderOptions(zIndex = if (curved) 10 else 0),
    )

    private fun barView(context: Context, s: Screen): View {
        val m = s.machine
        val row = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = rounded(Color.rgb(13, 15, 19), 99f, Color.rgb(74, 80, 90))
            setPadding(dp(14), 0, dp(6), 0)
        }
        row.addView(View(context).apply { background = rounded(m.color, 99f) }, LinearLayout.LayoutParams(dp(11), dp(11)).apply { marginEnd = dp(9) })
        row.addView(label(context, "${m.name} · ${s.index + 1}", 13f, Color.WHITE).apply { maxLines = 1 }, LinearLayout.LayoutParams(0, WRAP, 1f))
        val button = pill(context, "Focus", m.color, filled = true) { if (focus == m) leaveFocus() else enterFocus(s) }
        s.barButton = button
        row.addView(button, LinearLayout.LayoutParams(dp(96), dp(30)))
        return row
    }

    // ---- placing -----------------------------------------------------------

    private fun head(): Pose {
        val p = scene.getViewerPose()
        return if (p.t.y in 0.5f..2.3f) p else Pose(Vector3(p.t.x, 1.3f, p.t.z), p.q)
    }

    private fun yawOf(q: Quaternion): Float {
        val f = q * Vector3(0f, 0f, 1f)
        return Math.toDegrees(atan2(f.x, f.z).toDouble()).toFloat()
    }

    private fun onArc(centre: Vector3, yawDegrees: Float, radius: Float, y: Float): Vector3 {
        val a = Math.toRadians(yawDegrees.toDouble())
        return Vector3(centre.x + radius * sin(a).toFloat(), y, centre.z + radius * cos(a).toFloat())
    }

    /**
     * Where a screen goes before the user has moved it: computers sit in two
     * rows on an arc in front of the user, each computer's screens side by side.
     */
    private fun placeDefault(s: Screen) {
        val at = anchor ?: head().also { anchor = it }
        val step = Math.toDegrees(2.0 * atan((DEFAULT_WIDTH / 2 + 0.02f) / DEFAULT_RADIUS)).toFloat()
        val group = s.machine.slot / 2
        val side = if (group == 0) 0f else ((group + 1) / 2) * (if (group % 2 == 1) 1f else -1f)
        val n = s.machine.screens.size
        val yaw = yawOf(at.q) + side * 2.15f * step + (s.index - (n - 1) / 2f) * step
        val y = at.t.y + if (s.machine.slot % 2 == 0) 0.2f else -0.42f
        s.width = DEFAULT_WIDTH
        s.yaw = yaw
        s.pos = onArc(at.t, yaw, DEFAULT_RADIUS, y)
    }

    private fun placeControlDefault() {
        val at = anchor ?: head().also { anchor = it }
        control.yaw = yawOf(at.q)
        control.width = CONTROL_W
        control.pos = onArc(at.t, control.yaw, 0.75f, at.t.y - 0.55f)
    }

    private fun arrangeAll() {
        if (focus != null) leaveFocus()
        anchor = head()
        placeControlDefault()
        control.apply()
        save(control)
        for (m in machines) for (s in m.screens) {
            placeDefault(s)
            s.apply()
            save(s)
        }
    }

    private fun save(p: Placed) {
        prefs.edit().putString(p.key, "${p.pos.x},${p.pos.y},${p.pos.z},${p.yaw},${p.width}").apply()
    }

    private fun restore(p: Placed): Boolean {
        val v = prefs.getString(p.key, null)?.split(",")?.mapNotNull { it.toFloatOrNull() } ?: return false
        if (v.size != 5) return false
        p.pos = Vector3(v[0], v[1], v[2])
        p.yaw = v[3]
        p.width = v[4]
        return true
    }

    // ---- carrying things with the grip button --------------------------------

    private fun trackHover(entity: Entity, target: Placed) {
        systemManager.findSystem<SceneObjectSystem>().getSceneObject(entity)?.thenAccept { sceneObject ->
            sceneObject.addInputListener(object : InputListener {
                override fun onInput(receiver: SceneObject, hitInfo: HitInfo, sourceOfInput: Entity, changed: Int, clicked: Int, downTime: Long): Boolean {
                    hovers[sourceOfInput.id] = Hover(target, System.nanoTime())
                    return false
                }
            })
        }
    }

    /**
     * Runs every frame. While a controller's grip is held on something, that
     * thing stays fixed to the controller like on a stick, turned to face the
     * user. The thumbstick changes the stick's length and the thing's size.
     */
    private fun carry() {
        val now = System.nanoTime()
        val dt = ((now - lastFrame) / 1e9f).coerceIn(0f, 0.1f)
        lastFrame = now
        val squeeze = ButtonBits.ButtonSqueezeL or ButtonBits.ButtonSqueezeR
        val seen = HashSet<Long>()
        for (e in Query.where { has(Controller.id) }.eval()) {
            if (!e.isLocal()) continue
            val c = e.getComponent<Controller>()
            if (!c.isActive) continue
            if (!handsOn && c.type == ControllerType.HAND) continue
            val pose = e.tryGetComponent<Transform>()?.transform ?: continue
            val held = c.buttonState and squeeze != 0
            var grab = grabs[e.id]
            if (grab == null && held && c.changedButtons and squeeze != 0) {
                val h = hovers[e.id]
                if (h != null && now - h.at < 250_000_000L && h.target.movable && grabs.values.none { it.target === h.target }) {
                    grab = Grab(h.target, pose.q.inverse() * (h.target.pos - pose.t))
                    grabs[e.id] = grab
                    Log.i(TAG, "workspace: picked up ${h.target.key}")
                } else if (h == null) {
                    Log.i(TAG, "workspace: grip pressed but controller ${e.id} was never seen pointing at anything")
                }
            }
            if (grab == null) continue
            if (!held) {
                grabs.remove(e.id)
                save(grab.target)
                continue
            }
            seen.add(e.id)
            val t = grab.target
            val s = c.buttonState
            if (s and (ButtonBits.ButtonThumbLU or ButtonBits.ButtonThumbRU) != 0) grab.local = grab.local * (1f + 1.2f * dt)
            if (s and (ButtonBits.ButtonThumbLD or ButtonBits.ButtonThumbRD) != 0 && grab.local.length() > 0.35f) grab.local = grab.local * (1f - 1.2f * dt)
            if (t is Screen || t is Term) {
                if (s and (ButtonBits.ButtonThumbLR or ButtonBits.ButtonThumbRR) != 0) t.width = (t.width * (1f + 0.9f * dt)).coerceAtMost(4f)
                if (s and (ButtonBits.ButtonThumbLL or ButtonBits.ButtonThumbRL) != 0) t.width = (t.width * (1f - 0.9f * dt)).coerceAtLeast(0.25f)
            }
            t.pos = pose.t + pose.q * grab.local
            val eye = scene.getViewerPose().t
            t.yaw = Math.toDegrees(atan2(t.pos.x - eye.x, t.pos.z - eye.z).toDouble()).toFloat()
            t.apply()
        }
        // A controller that went away (put down, tracking lost) lets go.
        grabs.keys.filter { it !in seen }.forEach { id -> grabs.remove(id)?.let { save(it.target) } }
        followPanel(now)
    }

    private var panelAwaySince = 0L

    /**
     * Keeps the Computers panel within reach: it stays where it was put while
     * it is roughly in front of the user, and comes back to its place low in
     * front of them once they have turned or walked away from it.
     */
    private fun followPanel(now: Long) {
        if (controlEntity == null || grabs.values.any { it.target === control }) { panelAwaySince = 0L; return }
        val h = head()
        val dx = control.pos.x - h.t.x
        val dz = control.pos.z - h.t.z
        val off = abs(wrap(Math.toDegrees(atan2(dx, dz).toDouble()).toFloat() - yawOf(h.q)))
        if (off < PANEL_KEEP_DEGREES && hypot(dx, dz) in 0.3f..1.8f) { panelAwaySince = 0L; return }
        if (panelAwaySince == 0L) { panelAwaySince = now; return }
        if (now - panelAwaySince < 1_200_000_000L) return
        bringPanel()
    }

    private fun bringPanel() {
        panelAwaySince = 0L
        if (controlEntity == null) return
        val at = head()
        control.yaw = yawOf(at.q)
        control.width = CONTROL_W
        control.pos = onArc(at.t, control.yaw, 0.75f, at.t.y - 0.55f)
        control.apply()
    }

    // ---- focus -------------------------------------------------------------

    /**
     * Brings a computer forward: the chosen screen curved in front of the
     * user, the computer's other screens beside it on the same curve, in the
     * order they have on the computer.
     */
    private fun enterFocus(chosen: Screen) {
        if (focus != null) leaveFocus()
        val m = chosen.machine
        grabs.values.removeAll { it.target in m.screens }
        focus = m
        keyboardTo = m
        val at = head()
        val facing = yawOf(at.q)
        val span = Math.toDegrees((FOCUS_WIDTH / FOCUS_RADIUS).toDouble()).toFloat() + FOCUS_GAP_DEGREES
        val centreY = at.t.y - 0.05f
        for (s in m.screens) {
            val yaw = facing + (s.index - chosen.index) * span
            val onSurface = onArc(at.t, yaw, FOCUS_RADIUS, centreY)
            val h = FOCUS_WIDTH / s.aspect
            s.centre = Vector3(onSurface.x, centreY, onSurface.z)
            runCatching { s.panel?.reshape(videoSettings(s, curved = true).toPanelConfigOptions()) }
                .onFailure { Log.e(TAG, "workspace: could not curve the panel", it) }
            // A curved panel's own position is the centre of its circle, which is the user's head.
            val origin = if (CYLINDER_ORIGIN_AT_AXIS && s.panel != null) Vector3(at.t.x, centreY, at.t.z) else onSurface
            s.entity?.setComponents(Transform(Pose(origin, Quaternion(0f, yaw, 0f))), Scale(Vector3(1f, 1f, 1f)))
            s.bar?.setComponent(Transform(Pose(Vector3(onSurface.x, centreY - h / 2 - BAR_GAP - BAR_H / 2, onSurface.z), Quaternion(0f, yaw, 0f))))
            s.barButton?.text = "Exit focus"
        }
        Log.i(TAG, "workspace: focus on ${m.name}")
    }

    private fun leaveFocus() {
        val m = focus ?: return
        focus = null
        for (s in m.screens) {
            runCatching { s.panel?.reshape(videoSettings(s, curved = false).toPanelConfigOptions()) }
                .onFailure { Log.e(TAG, "workspace: could not flatten the panel", it) }
            s.apply()
            s.barButton?.text = "Focus"
        }
    }

    // ---- input -------------------------------------------------------------

    /**
     * Turns a controller ray (or a hand pinch) on a screen into mouse input:
     * trigger is the left button, A or X the right, and the thumbstick scrolls.
     * The computer has one pointer, so a drag started on one screen simply
     * continues on whichever of its screens the ray is on.
     */
    private fun pointerOn(screen: Screen) = object : InputListener {
        override fun onInput(receiver: SceneObject, hitInfo: HitInfo, sourceOfInput: Entity, changed: Int, clicked: Int, downTime: Long): Boolean {
            if (ignoredHand(sourceOfInput)) return true
            hovers[sourceOfInput.id] = Hover(screen, System.nanoTime())
            if (grabs.isNotEmpty()) return true // something is being carried; the thumbstick belongs to that
            keyboardTo = screen.machine
            keyboardTerm = null
            val uv = hitInfo.textureCoordinate
            val x = uv.x.coerceIn(0f, 1f)
            val y = uv.y.coerceIn(0f, 1f)
            mouseOn = screen // a real mouse carries on from where the ray left the pointer
            mx = x
            my = y
            val stream = screen.stream
            if (x != screen.lastX || y != screen.lastY) {
                screen.lastX = x
                screen.lastY = y
                stream.send("""{"t":"m","x":$x,"y":$y}""")
            }
            fun button(bits: Int, index: Int) {
                if (changed and bits != 0) {
                    val down = clicked and bits != 0
                    if (down) Log.i(TAG, "workspace: press at uv=(${uv.x}, ${uv.y})")
                    stream.send("""{"t":"b","b":$index,"d":$down,"x":$x,"y":$y}""")
                }
            }
            button(ButtonBits.ButtonTriggerL or ButtonBits.ButtonTriggerR, 0)
            button(ButtonBits.ButtonA or ButtonBits.ButtonX, 1)
            val up = ButtonBits.ButtonThumbLU or ButtonBits.ButtonThumbRU
            val down = ButtonBits.ButtonThumbLD or ButtonBits.ButtonThumbRD
            if (clicked and up != 0) stream.send("""{"t":"s","dx":0,"dy":$SCROLL_STEP}""")
            if (clicked and down != 0) stream.send("""{"t":"s","dx":0,"dy":${-SCROLL_STEP}}""")
            return true
        }
    }

    // ---- a real mouse ------------------------------------------------------
    //
    // A mouse paired with the headset drives the pointer of one screen at a
    // time. It starts on the screen the user is looking at, and after a pause
    // it comes to wherever they are looking now. Pushing it past an edge takes
    // it to the screen on that side.

    private var mouseOn: Screen? = null
    private var mx = 0.5f
    private var my = 0.5f
    private var mouseButtons = 0
    private var mouseAt = 0L
    private var mouseLogged = 0
    private var rawX = Float.NaN
    private var rawY = Float.NaN

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus) return
        // Captured, the mouse reports plain movement and the headset's own cursor stays away.
        runCatching {
            val v = window.decorView
            v.isFocusable = true
            v.isFocusableInTouchMode = true
            v.requestFocus()
            v.setOnCapturedPointerListener { _, ev -> onMouse(ev, captured = true) }
            v.requestPointerCapture()
        }.onFailure { Log.w(TAG, "workspace: could not capture the mouse", it) }
    }

    private fun isMouse(ev: MotionEvent) =
        ev.isFromSource(InputDevice.SOURCE_MOUSE) || ev.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE)

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        if (isMouse(ev)) onMouse(ev, ev.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE)) else super.dispatchGenericMotionEvent(ev)

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean =
        if (isMouse(ev)) onMouse(ev, captured = false) else super.dispatchTouchEvent(ev)

    private fun wrap(degrees: Float) = ((degrees % 360f) + 540f) % 360f - 180f

    /** Which way a screen lies from the user's head: degrees to the right, degrees up. */
    private fun bearing(s: Screen, from: Vector3): Pair<Float, Float> {
        val dx = s.centre.x - from.x
        val dy = s.centre.y - from.y
        val dz = s.centre.z - from.z
        return Math.toDegrees(atan2(dx, dz).toDouble()).toFloat() to Math.toDegrees(atan2(dy, hypot(dx, dz)).toDouble()).toFloat()
    }

    private fun liveScreens() = machines.filter { it.connected }.flatMap { it.screens }.filter { it.stream.connected }

    private fun lookedAt(): Screen? {
        val h = head()
        val f = h.q * Vector3(0f, 0f, 1f)
        val az = Math.toDegrees(atan2(f.x, f.z).toDouble()).toFloat()
        val el = Math.toDegrees(atan2(f.y, hypot(f.x, f.z)).toDouble()).toFloat()
        return liveScreens().minByOrNull { val (a, e) = bearing(it, h.t); hypot(wrap(a - az), e - el) }
    }

    /** The nearest screen in the given direction (right and up are positive). */
    private fun neighbour(from: Screen, right: Int, up: Int): Screen? {
        val at = head().t
        val (az, el) = bearing(from, at)
        var best: Screen? = null
        var bestScore = 120f
        for (c in liveScreens()) {
            if (c === from) continue
            val (a, e) = bearing(c, at)
            val along = if (right != 0) wrap(a - az) * right else (e - el) * up
            val across = if (right != 0) abs(e - el) else abs(wrap(a - az))
            if (along < 3f) continue
            val score = along + 2f * across
            if (score < bestScore) { bestScore = score; best = c }
        }
        return best
    }

    private fun mouseTo(s: Screen, x: Float, y: Float, why: String) {
        if (mouseOn !== s) Log.i(TAG, "workspace: mouse on ${s.machine.name} screen ${s.index + 1} ($why)")
        mouseOn = s
        keyboardTo = s.machine
        mx = x
        my = y
    }

    private fun onMouse(ev: MotionEvent, captured: Boolean): Boolean {
        if (mouseLogged < 6) {
            mouseLogged++
            Log.i(TAG, "workspace: mouse event action=${ev.actionMasked} source=0x${Integer.toHexString(ev.source)} captured=$captured")
        }
        val now = System.nanoTime()
        var s = mouseOn?.takeIf { it.machine.connected && it.stream.connected }
        when (ev.actionMasked) {
            MotionEvent.ACTION_MOVE, MotionEvent.ACTION_HOVER_MOVE, MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP -> {
                var dx: Float
                var dy: Float
                if (captured) {
                    dx = ev.x
                    dy = ev.y
                    for (i in 0 until ev.historySize) { dx += ev.getHistoricalX(i); dy += ev.getHistoricalY(i) }
                } else {
                    dx = ev.getAxisValue(MotionEvent.AXIS_RELATIVE_X)
                    dy = ev.getAxisValue(MotionEvent.AXIS_RELATIVE_Y)
                    for (i in 0 until ev.historySize) {
                        dx += ev.getHistoricalAxisValue(MotionEvent.AXIS_RELATIVE_X, i)
                        dy += ev.getHistoricalAxisValue(MotionEvent.AXIS_RELATIVE_Y, i)
                    }
                    if (dx == 0f && dy == 0f && !rawX.isNaN()) { dx = ev.x - rawX; dy = ev.y - rawY }
                    rawX = ev.x
                    rawY = ev.y
                }
                if (dx == 0f && dy == 0f) return true
                // First movement, or movement after a pause: the pointer comes to the screen being looked at.
                if (mouseButtons == 0 && (s == null || now - mouseAt > MOUSE_IDLE_NANOS)) {
                    val seen = lookedAt()
                    if (seen != null && seen !== s) { mouseTo(seen, 0.5f, 0.5f, "looked at"); s = seen }
                }
                mouseAt = now
                val on = s ?: return true
                mx += dx * MOUSE_SPEED / MOUSE_REFERENCE
                my += dy * MOUSE_SPEED / (MOUSE_REFERENCE / on.aspect)
                if (mouseButtons == 0) {
                    val next = when {
                        mx > 1f + EDGE_PUSH -> neighbour(on, 1, 0)?.also { mouseTo(it, 0f, my.coerceIn(0f, 1f), "pushed right") }
                        mx < -EDGE_PUSH -> neighbour(on, -1, 0)?.also { mouseTo(it, 1f, my.coerceIn(0f, 1f), "pushed left") }
                        my < -EDGE_PUSH -> neighbour(on, 0, 1)?.also { mouseTo(it, mx.coerceIn(0f, 1f), 1f, "pushed up") }
                        my > 1f + EDGE_PUSH -> neighbour(on, 0, -1)?.also { mouseTo(it, mx.coerceIn(0f, 1f), 0f, "pushed down") }
                        else -> null
                    }
                    if (next == null) {
                        mx = mx.coerceIn(-EDGE_PUSH / 2, 1f + EDGE_PUSH / 2)
                        my = my.coerceIn(-EDGE_PUSH / 2, 1f + EDGE_PUSH / 2)
                    }
                    mouseOn?.stream?.send("""{"t":"m","x":${mx.coerceIn(0f, 1f)},"y":${my.coerceIn(0f, 1f)}}""")
                } else {
                    // Dragging: the computer follows the pointer onto its other screens by itself.
                    mx = mx.coerceIn(-1f, 2f)
                    my = my.coerceIn(-1f, 2f)
                    on.stream.send("""{"t":"m","x":$mx,"y":$my}""")
                }
            }
            MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.ACTION_BUTTON_RELEASE -> {
                val b = when (ev.actionButton) {
                    MotionEvent.BUTTON_PRIMARY -> 0
                    MotionEvent.BUTTON_SECONDARY -> 1
                    MotionEvent.BUTTON_TERTIARY -> 2
                    else -> return true
                }
                val down = ev.actionMasked == MotionEvent.ACTION_BUTTON_PRESS
                if (s == null && down) lookedAt()?.let { mouseTo(it, 0.5f, 0.5f, "looked at"); s = it }
                val on = s ?: return true
                mouseButtons = if (down) mouseButtons or (1 shl b) else mouseButtons and (1 shl b).inv()
                if (!down && mouseButtons == 0) { mx = mx.coerceIn(0f, 1f); my = my.coerceIn(0f, 1f) }
                on.stream.send("""{"t":"b","b":$b,"d":$down,"x":${mx.coerceIn(0f, 1f)},"y":${my.coerceIn(0f, 1f)}}""")
            }
            MotionEvent.ACTION_SCROLL -> {
                val on = s ?: return true
                val dx = ev.getAxisValue(MotionEvent.AXIS_HSCROLL) * MOUSE_SCROLL
                val dy = ev.getAxisValue(MotionEvent.AXIS_VSCROLL) * MOUSE_SCROLL
                on.stream.send("""{"t":"s","dx":$dx,"dy":$dy}""")
            }
        }
        return true
    }

    /** A Bluetooth keyboard types into the computer the pointer was last on. */
    override fun dispatchKeyEvent(ev: KeyEvent): Boolean {
        if (ev.keyCode == KeyEvent.KEYCODE_BACK || ev.source and InputDevice.SOURCE_GAMEPAD == InputDevice.SOURCE_GAMEPAD) {
            return super.dispatchKeyEvent(ev)
        }
        // Ctrl+Alt shortcuts are for the workspace itself.
        if (ev.isCtrlPressed && ev.isAltPressed && (ev.keyCode == KeyEvent.KEYCODE_Q || ev.keyCode == KeyEvent.KEYCODE_C)) {
            if (ev.action == KeyEvent.ACTION_DOWN && ev.repeatCount == 0) {
                if (ev.keyCode == KeyEvent.KEYCODE_Q) finish() else bringPanel()
            }
            return true
        }
        // A terminal the pointer was last on takes the keyboard.
        keyboardTerm?.view?.let { v ->
            // Focus inside the panel (without the soft keyboard), so the key reaches the terminal.
            if (!v.pane.hasFocus()) v.pane.requestFocus()
            if (v.pane.dispatchKeyEvent(ev)) return true
        }
        val stream = keyboardTo?.screens?.firstOrNull { it.stream.connected }?.stream ?: return super.dispatchKeyEvent(ev)
        if (ev.action == KeyEvent.ACTION_DOWN || ev.action == KeyEvent.ACTION_UP) {
            stream.send("""{"t":"k","c":${ev.keyCode},"d":${ev.action == KeyEvent.ACTION_DOWN},"m":${ev.metaState}}""")
        }
        return true
    }

    // ---- small view helpers ------------------------------------------------

    private fun dp(v: Int) = (v * resources.displayMetrics.density).toInt()

    private fun rounded(fill: Int, radiusDp: Float, stroke: Int? = null) = GradientDrawable().apply {
        setColor(fill)
        cornerRadius = radiusDp * resources.displayMetrics.density
        if (stroke != null) setStroke(dp(1).coerceAtLeast(1), stroke)
    }

    private fun label(context: Context, text: String, sp: Float, color: Int, bold: Boolean = false) = TextView(context).apply {
        this.text = text
        textSize = sp
        setTextColor(color)
        if (bold) typeface = Typeface.DEFAULT_BOLD
    }

    private fun pill(context: Context, text: String, color: Int, filled: Boolean, onClick: () -> Unit) = TextView(context).apply {
        this.text = text
        textSize = 12.5f
        typeface = Typeface.DEFAULT_BOLD
        gravity = Gravity.CENTER
        setTextColor(if (filled) Color.rgb(11, 13, 16) else color)
        background = rounded(if (filled) color else Color.TRANSPARENT, 99f, color)
        isClickable = true
        setOnClickListener { onClick() }
    }

    companion object {
        private fun colorOf(name: String) = COLORS[(name.hashCode() and 0x7fffffff) % COLORS.size]
        private const val TAG = "unafk"
        private const val HOST_PORT = 47800L
        private const val BASE_WIDTH = 1f // metres; a flat screen panel is made this wide and then scaled
        private const val DEFAULT_WIDTH = 0.8f
        private const val DEFAULT_RADIUS = 1.5f
        private const val FOCUS_WIDTH = 1.6f // metres along the curve, per screen
        private const val FOCUS_RADIUS = 1.2f
        private const val FOCUS_GAP_DEGREES = 2f
        private const val CYLINDER_ORIGIN_AT_AXIS = true
        private const val BAR_W = 0.36f
        private const val BAR_H = 0.045f
        private const val BAR_GAP = 0.015f
        private const val CONTROL_W = 0.44f
        private const val CONTROL_H = 0.44f
        private const val DP_PER_METER = 1000f
        private const val TERM_W = 1f // metres; a terminal panel is made this wide and then scaled
        private const val TERM_H = 0.62f
        private const val TERM_DP_PER_METER = 900f
        private const val TERM_DEFAULT_WIDTH = 0.9f
        private const val SCROLL_STEP = 12
        private const val MOUSE_SPEED = 1.4f
        private const val MOUSE_REFERENCE = 1920f // mouse counts across a screen at speed 1
        private const val MOUSE_SCROLL = 40f
        private const val MOUSE_IDLE_NANOS = 1_500_000_000L
        private const val EDGE_PUSH = 0.03f
        private const val PANEL_KEEP_DEGREES = 70f
        private const val MATCH = LinearLayout.LayoutParams.MATCH_PARENT
        private const val WRAP = LinearLayout.LayoutParams.WRAP_CONTENT
        private val GREY = Color.rgb(160, 167, 178)
        private val COLORS = intArrayOf(
            Color.rgb(76, 154, 255), Color.rgb(76, 208, 138), Color.rgb(255, 177, 76), Color.rgb(181, 140, 255),
            Color.rgb(255, 122, 144), Color.rgb(90, 214, 224),
        )
    }
}
