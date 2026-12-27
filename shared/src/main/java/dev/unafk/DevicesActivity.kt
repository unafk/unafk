package dev.unafk

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.Log
import android.view.Gravity
import android.view.View
import android.view.WindowInsets
import android.widget.Button
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.qrcode.QRCodeWriter
import dev.unafk.shared.R
import org.json.JSONObject
import tsbridge.Tsbridge
import java.io.File
import java.net.InetSocketAddress
import java.net.Socket
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import kotlin.concurrent.thread

/**
 * The first screen of both apps: sign this device in to Tailscale and list
 * the user's computers. Tailscale runs inside the app (see tsbridge/), so no
 * VPN app is needed. Everything is polled from the bridge as one JSON status
 * blob. Each app says what choosing a computer does.
 *
 * A tailnet also holds phones and other devices that cannot be opened. Each
 * online device is asked once in a while whether unafk host answers on it,
 * and whether SSH does (port 22, or Tailscale SSH as the status says). Those
 * with the host open their screen; those with only SSH open a terminal; the
 * rest are folded away below.
 */
abstract class DevicesActivity : Activity() {
    /** Used for this device's Tailscale name when the system has none. */
    protected open val fallbackName: String get() = "headset"

    /** What the text calls this device. */
    protected open val deviceWord: String get() = "headset"

    /** Extra buttons shown above the list once signed in. */
    protected open fun extraButtons(): List<Button> = emptyList()

    /** Which app the hosts are asked about when updating: "" the headset app, "android" the phone app. */
    protected open val updateName: String get() = ""

    /** Whether to look for a newer build by itself once the computers are known. It is only offered, not installed. */
    protected open val looksForUpdates: Boolean get() = false

    /** An "Update app" button: asks each reachable computer for a newer build and installs the first one offered. */
    protected fun updateButton() = Button(this).apply {
        text = "Update app"
        setOnClickListener { checkForUpdate(install = true, quiet = false) }
    }

    /**
     * One device of the tailnet. [host] is whether unafk host answered on it,
     * [ssh] whether it takes SSH (Tailscale SSH is on, or port 22 answered);
     * each is null while not known. [terminalOnly]: it has no host (and never
     * had one) but takes SSH, so it opens as a terminal.
     */
    class Computer(
        val name: String, val ip: String, val os: String, val online: Boolean, val path: String, val screens: Int, val host: Boolean?,
        val ssh: Boolean? = null, val terminalOnly: Boolean = false,
    )

    /** What is known about the device at [ip], as of the last look. */
    protected fun computer(ip: String): Computer? = computers[ip]

    /** The user picked a computer. [online] lists every computer that can be opened as name to address. */
    protected abstract fun openDevice(name: String, ip: String, online: List<Pair<String, String>>)

    /** The user asked for a terminal on a computer. */
    protected open fun openTerminal(name: String, ip: String) {
        startActivity(
            Intent(this, TerminalActivity::class.java)
                .putExtra(TerminalActivity.EXTRA_NAME, name)
                .putExtra(TerminalActivity.EXTRA_IP, ip)
        )
    }

    private val ui = Handler(Looper.getMainLooper())
    @Volatile private var running = false

    /** The one thread that polls the bridge. A thread that is no longer this one stops. */
    @Volatile private var poller: Thread? = null

    private lateinit var signInPage: LinearLayout
    private lateinit var listPage: LinearLayout
    private lateinit var netLine: TextView
    private lateinit var status: Ui.Banner
    private lateinit var updateCard: LinearLayout
    private lateinit var updateTitle: TextView
    private lateinit var updateFrom: TextView
    private lateinit var updateFill: View
    private lateinit var updateRest: View
    private lateinit var readyLabel: TextView
    private lateinit var ready: LinearLayout
    private lateinit var others: LinearLayout
    private lateinit var footer: LinearLayout
    private lateinit var qr: ImageView
    private lateinit var link: TextView
    private lateinit var noBrowser: TextView
    private val extras = mutableListOf<Button>()
    private var shownAuthUrl = ""
    private var shownDevices = ""
    private var othersOpen = false
    private var lastStatus: JSONObject? = null

    /** Every computer that can be opened as name to address, as of the last look. */
    @Volatile protected var onlineDevices: List<Pair<String, String>> = emptyList()
        private set

    private val computers = ConcurrentHashMap<String, Computer>()

    // ---- which devices run the host --------------------------------------

    private class Probe {
        @Volatile var host: Boolean? = null
        @Volatile var ssh: Boolean? = null
        @Volatile var screens = 0
        @Volatile var at = 0L
        @Volatile var busy = false
    }

    private val probes = ConcurrentHashMap<String, Probe>()
    @Volatile private var probeVersion = 0

    private fun prefs() = getSharedPreferences("unafk", Context.MODE_PRIVATE)

    /** Addresses where the host has answered before; they stay in the list while offline or slow to answer. */
    private fun knownHosts(): Set<String> = prefs().getStringSet("hosts", emptySet()) ?: emptySet()

    /** Addresses where SSH has answered before; terminal-only computers stay in the list while offline. */
    private fun knownSsh(): Set<String> = prefs().getStringSet("ssh", emptySet()) ?: emptySet()

    /** [tailscaleSsh]: the status says Tailscale SSH is on there, so port 22 need not be asked. */
    private fun probeIfDue(ip: String, tailscaleSsh: Boolean) {
        val p = probes.getOrPut(ip) { Probe() }
        val age = System.currentTimeMillis() - p.at
        if (p.busy || age < (if (p.host == true || p.ssh == true) 120_000 else 30_000)) return
        p.busy = true
        thread(name = "probe-$ip") {
            var host = false
            var screens = 0
            var tunnel = 0L
            try {
                tunnel = Tsbridge.openTunnel(ip, HOST_PORT)
                Socket().use { s ->
                    s.connect(InetSocketAddress("127.0.0.1", tunnel.toInt()), 3000)
                    s.soTimeout = 6000
                    s.getOutputStream().write("{\"cmd\":\"displays\"}\n".toByteArray())
                    val reply = JSONObject(ScreenStream.readLine(s.getInputStream()))
                    // A paused host answers with an error instead of its screens; it is still a host.
                    host = reply.has("displays") || reply.has("error")
                    screens = reply.optJSONArray("displays")?.length() ?: 0
                }
            } catch (e: Exception) {
                // nothing answered: not a host, or not reachable right now
            } finally {
                if (tunnel != 0L) runCatching { Tsbridge.closeTunnel(tunnel) }
            }
            val ssh = tailscaleSsh || runCatching { Tsbridge.probe(ip, SSH_PORT, 3000) }.getOrDefault(false)
            val changed = p.host != host || p.screens != screens || p.ssh != ssh
            p.host = host
            p.ssh = ssh
            p.screens = screens
            p.at = System.currentTimeMillis()
            p.busy = false
            if (host && ip !in knownHosts()) prefs().edit().putStringSet("hosts", knownHosts() + ip).apply()
            if (ssh && ip !in knownSsh()) prefs().edit().putStringSet("ssh", knownSsh() + ip).apply()
            if (changed) {
                probeVersion++
                ui.post { lastStatus?.let { if (running) render(it) } }
            }
        }
    }

    // ---- updating the app -------------------------------------------------

    private sealed class Update {
        object None : Update()
        object Looking : Update()
        class Offered(val from: String) : Update()
        class Downloading(val percent: Int, val from: String) : Update()
        class Installing(val from: String) : Update()
        object Latest : Update()
        class Failed(val why: String) : Update()
    }

    @Volatile private var updating = false
    private var lookedForUpdate = false

    /**
     * Asks every computer for a newer build. With [install] the first one
     * offered is downloaded and installed, otherwise it is only offered.
     * [quiet] says nothing unless there is one.
     */
    protected fun checkForUpdate(install: Boolean, quiet: Boolean) {
        if (updating) return
        updating = true
        if (!quiet) show(Update.Looking)
        thread(name = "update") {
            var result: Update = if (quiet) Update.None else Update.Latest
            try {
                val devices = onlineDevices
                if (devices.isEmpty() && !quiet) result = Update.Failed("No computer is reachable.")
                // Ask them all at once: one that is slow to answer should not hold up the rest.
                val offers = java.util.Collections.synchronizedList(mutableListOf<Pair<String, Long>>())
                devices.map { (name, ip) ->
                    thread(name = "update-check-$name") {
                        var tunnel = 0L
                        try {
                            tunnel = Tsbridge.openTunnel(ip, HOST_PORT)
                            if (Updater.available(applicationContext, tunnel.toInt(), updateName)) { offers.add(name to tunnel); tunnel = 0L }
                        } catch (e: Exception) {
                            // not a host
                        } finally {
                            if (tunnel != 0L) runCatching { Tsbridge.closeTunnel(tunnel) }
                        }
                    }
                }.forEach { it.join() }
                val offer = offers.firstOrNull()
                if (offer != null) {
                    val from = offer.first
                    result = if (!install) Update.Offered(from) else try {
                        show(Update.Downloading(0, from))
                        Updater.install(applicationContext, offer.second.toInt(), updateName) { message ->
                            val percent = Regex("(\\d+)%").find(message)?.groupValues?.get(1)?.toIntOrNull()
                            show(if (percent != null) Update.Downloading(percent, from) else Update.Installing(from))
                        }
                        Update.Installing(from)
                    } catch (e: Exception) {
                        Log.w(TAG, "update from $from failed", e)
                        Update.Failed("$from couldn't be reached. Try again.")
                    }
                }
                for ((_, tunnel) in offers) runCatching { Tsbridge.closeTunnel(tunnel) }
            } finally {
                updating = false
                show(result)
            }
        }
    }

    private fun show(u: Update) = ui.post {
        ui.removeCallbacks(clearUpdate)
        val progress = u is Update.Downloading || u is Update.Installing
        updateCard.visibility = if (progress) View.VISIBLE else View.GONE
        status.setOnClickListener(null)
        when (u) {
            is Update.None -> status.show(null)
            is Update.Looking -> status.show(Ui.Notice(Ui.Tone.INFO, R.drawable.ic_loader, "Looking for an update", "Asking your computers."))
            is Update.Offered -> {
                status.show(Ui.Notice(Ui.Tone.INFO, R.drawable.ic_package, "Update available", "From ${u.from}. Tap to install."))
                status.setOnClickListener { checkForUpdate(install = true, quiet = false) }
            }
            is Update.Downloading -> {
                status.show(null)
                updateTitle.text = "Downloading update · ${u.percent}%"
                updateFrom.text = "FROM ${u.from.uppercase(Locale.ROOT)}"
                setUpdateProgress(u.percent)
            }
            is Update.Installing -> {
                status.show(null)
                updateTitle.text = "Installing update"
                updateFrom.text = "FROM ${u.from.uppercase(Locale.ROOT)}"
                setUpdateProgress(100)
            }
            is Update.Latest -> {
                status.show(Ui.Notice(Ui.Tone.GOOD, R.drawable.ic_check, "You have the latest version", "v$version"))
                ui.postDelayed(clearUpdate, 5000)
            }
            is Update.Failed -> {
                status.show(Ui.Notice(Ui.Tone.BAD, R.drawable.ic_circle_alert, "Update failed", u.why))
                status.setOnClickListener { checkForUpdate(install = true, quiet = false) }
            }
        }
    }

    private val clearUpdate = Runnable { status.show(null) }

    private fun setUpdateProgress(percent: Int) {
        (updateFill.layoutParams as LinearLayout.LayoutParams).weight = percent.toFloat()
        (updateRest.layoutParams as LinearLayout.LayoutParams).weight = (100 - percent).toFloat()
        updateFill.requestLayout()
    }

    private val version: String by lazy {
        runCatching { packageManager.getPackageInfo(packageName, 0).versionName }.getOrNull() ?: "?"
    }

    // ---- life cycle -------------------------------------------------------

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(buildLayout())
    }

    override fun onStart() {
        super.onStart()
        running = true
        // A stop and a start in quick succession must not leave two of these.
        poller?.interrupt()
        poller = thread(name = "tsbridge-poll", start = false) {
            fun mine() = running && poller === Thread.currentThread()
            try {
                Tsbridge.start(File(filesDir, "tailscale").absolutePath, deviceName())
            } catch (e: Exception) {
                Log.e(TAG, "start failed", e)
                ui.post {
                    signInPage.visibility = View.GONE
                    listPage.visibility = View.VISIBLE
                    status.show(Ui.Notice(Ui.Tone.BAD, R.drawable.ic_circle_alert, "Could not start Tailscale", e.message ?: ""))
                }
                return@thread
            }
            // Developer shortcut: `am start -n dev.unafk/.MainActivity --es stream <ip>`
            var autoStream = intent.getStringExtra("stream")
            var last = ""
            while (mine()) {
                val raw = Tsbridge.statusJSON()
                if (!mine()) break
                val status = JSONObject(raw)
                val summary = "state=${status.optString("state")} authUrl=${status.optString("authUrl").isNotEmpty()} " +
                    "devices=${status.optJSONArray("devices")?.length()} error=${status.optString("error")}"
                if (summary != last) { Log.i(TAG, summary); last = summary }
                ui.post { if (running) render(status) }
                if (autoStream != null && status.optString("state") == "Running") {
                    val ip = autoStream
                    autoStream = null
                    intent.removeExtra("stream")
                    ui.post { openDevice(ip, ip, listOf(ip to ip)) }
                }
                try { Thread.sleep(1500) } catch (e: InterruptedException) { break }
            }
        }.also { it.start() }
    }

    override fun onStop() {
        super.onStop()
        // Only the polling stops. Tailscale keeps running in the app, so a
        // sign-in approved in the browser is there when this comes back.
        running = false
        poller?.interrupt()
    }

    private fun deviceName(): String {
        val name = Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME)
            ?: android.os.Build.MODEL ?: fallbackName
        return name.lowercase().replace(Regex("[^a-z0-9]+"), "-").trim('-').ifEmpty { fallbackName }
    }

    // ---- what is shown ----------------------------------------------------

    private var startNotice: Ui.Notice? = null

    private fun render(s: JSONObject) {
        lastStatus = s
        val state = s.optString("state")
        val authUrl = s.optString("authUrl")
        val error = s.optString("error")
        val signIn = state == "NeedsLogin" && authUrl.isNotEmpty()
        signInPage.visibility = if (signIn) View.VISIBLE else View.GONE
        listPage.visibility = if (signIn) View.GONE else View.VISIBLE
        val signedIn = state == "Running"
        footer.visibility = if (signedIn) View.VISIBLE else View.INVISIBLE
        for (b in extras) b.visibility = if (signedIn) View.VISIBLE else View.GONE

        if (signIn) {
            if (authUrl != shownAuthUrl) {
                qr.setImageBitmap(qrBitmap(authUrl))
                link.text = authUrl.removePrefix("https://")
                noBrowser.visibility = View.GONE
                shownAuthUrl = authUrl
            }
            return
        }
        shownAuthUrl = ""
        if (signedIn) {
            if (startNotice != null) {
                startNotice = null
                status.show(null)
            }
            val self = s.optJSONObject("self")
            netLine.text = "${s.optString("tailnet")} · this $deviceWord ${self?.optString("ip") ?: ""}".uppercase(Locale.ROOT)
            renderDevices(s)
            return
        }
        netLine.text = ""
        readyLabel.visibility = View.GONE
        ready.visibility = View.GONE
        others.visibility = View.GONE
        updateCard.visibility = View.GONE
        shownDevices = ""
        val notice = if (state == "NeedsMachineAuth") {
            Ui.Notice(Ui.Tone.WARN, R.drawable.ic_user_check, "Waiting for approval", "An admin of the network has to approve this $deviceWord.")
        } else {
            Ui.Notice(Ui.Tone.INFO, R.drawable.ic_loader, "Connecting to your network", error.ifEmpty { "Starting up. Nothing to do yet." })
        }
        startNotice = notice
        status.setOnClickListener(null)
        status.show(notice)
    }

    private fun renderDevices(s: JSONObject) {
        val devices = s.optJSONArray("devices") ?: return
        val all = (0 until devices.length()).map { devices.getJSONObject(it) }
        for (d in all) if (d.optBoolean("online")) probeIfDue(d.optString("ip"), d.optBoolean("ssh"))
        // Rebuilding the rows on every poll would swallow a click that is in
        // progress (the row under the pointer is replaced between press and
        // release), so only rebuild when something actually changed.
        val key = "$devices|$probeVersion|$othersOpen"
        if (key == shownDevices) return
        shownDevices = key

        val known = knownHosts()
        val knownSsh = knownSsh()
        val openable = mutableListOf<Computer>()
        val rest = mutableListOf<Computer>()
        computers.clear()
        for (d in all) {
            val ip = d.optString("ip")
            val probe = probes[ip]
            val ssh = if (d.optBoolean("ssh")) true else probe?.ssh
            // A computer that had the host before stays a host computer while the host is stopped.
            val terminalOnly = ssh == true && ip !in known && (probe?.host == false || !d.optBoolean("online"))
            val c = Computer(d.optString("name"), ip, d.optString("os"), d.optBoolean("online"), d.optString("path"), probe?.screens ?: 0, probe?.host, ssh, terminalOnly)
            computers[ip] = c
            val desktop = c.os.lowercase(Locale.ROOT) in setOf("macos", "linux", "windows")
            when {
                c.online && (c.host == true || ip in known || (c.host == null && desktop)) -> openable.add(c)
                c.online && c.terminalOnly -> openable.add(c)
                !c.online && (ip in known || ip in knownSsh || d.optBoolean("ssh")) -> openable.add(c)
                else -> rest.add(c)
            }
        }
        // The computers whose screen can be opened; terminal-only ones are not among them.
        val online = openable.filter { it.online && !it.terminalOnly }.map { it.name to it.ip }
        onlineDevices = online

        ready.removeAllViews()
        readyLabel.visibility = if (openable.isEmpty()) View.GONE else View.VISIBLE
        ready.visibility = readyLabel.visibility
        for ((i, c) in openable.withIndex()) {
            if (i > 0) ready.addView(Ui.divider(this))
            ready.addView(Ui.DeviceRow(this).apply {
                val os = c.os.ifEmpty { "computer" }
                val icon = Ui.deviceIcon(c.name, c.os)
                // What it has; the network path is added only when it is relayed (slower).
                val what = if (c.terminalOnly) "terminal only" else "host installed"
                when {
                    !c.online -> { set(icon, c.name, os, dim = true); tag("OFFLINE", Ui.FAINT) }
                    c.host == null && c.ip !in known -> set(icon, c.name, "$os · checking…")
                    c.path == "relay" -> set(icon, c.name, "$os · $what · relayed", Ui.WARN)
                    else -> set(icon, c.name, "$os · $what")
                }
                if (c.online) {
                    chevron()
                    background = Ui.pressable(context, 0, Ui.SURFACE2, radius = 0f)
                    isClickable = true
                    if (c.terminalOnly) {
                        setOnClickListener { openTerminal(c.name, c.ip) }
                    } else {
                        setOnClickListener { openDevice(c.name, c.ip, online) }
                        if (c.ssh == true) button("Terminal") { openTerminal(c.name, c.ip) }
                    }
                }
            }, LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP))
        }
        if (openable.isEmpty() && startNotice == null && status.shown == null) {
            status.show(Ui.Notice(Ui.Tone.INFO, R.drawable.ic_inbox, "No computers yet", "Computers with the host or SSH show up here."))
        } else if (openable.isNotEmpty() && status.shown?.title == "No computers yet") {
            status.show(null)
        }

        others.removeAllViews()
        others.visibility = if (rest.isEmpty()) View.GONE else View.VISIBLE
        if (rest.isNotEmpty()) {
            others.addView(LinearLayout(this).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(Ui.icon(context, R.drawable.ic_smartphone, Ui.FAINT, 18f))
                addView(LinearLayout(context).apply {
                    orientation = LinearLayout.VERTICAL
                    addView(Ui.text(context, if (rest.size == 1) "1 other device" else "${rest.size} other devices", 14f, Ui.MUTED, 500))
                    addView(Ui.label(context, "No host or SSH", 12f, Ui.FAINT), LinearLayout.LayoutParams(Ui.WRAP, Ui.WRAP).apply { topMargin = dp(2) })
                }, LinearLayout.LayoutParams(0, Ui.WRAP, 1f).apply { marginStart = dp(12) })
                addView(Ui.icon(context, if (othersOpen) R.drawable.ic_chevron_up else R.drawable.ic_chevron_down, Ui.FAINT, 18f))
            })
            if (othersOpen) for (c in rest) {
                others.addView(LinearLayout(this).apply {
                    gravity = Gravity.CENTER_VERTICAL
                    alpha = if (c.online) 1f else 0.45f
                    addView(Ui.text(context, c.name, 14f, Ui.MUTED), LinearLayout.LayoutParams(0, Ui.WRAP, 1f))
                    addView(Ui.label(context, c.os + if (c.online) "" else " · offline", 12f, Ui.FAINT))
                }, LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP).apply { topMargin = dp(12); marginStart = dp(30) })
            }
        }

        if (looksForUpdates && !lookedForUpdate && online.isNotEmpty() && openable.none { it.online && it.host == null }) {
            lookedForUpdate = true
            checkForUpdate(install = false, quiet = true)
        }
    }

    private fun buildLayout(): View {
        // ---- sign in ----
        qr = ImageView(this)
        // Large and selectable: it can be copied, or typed on another device.
        link = Ui.label(this, "", 16f, Ui.TEXT, caps = false).apply {
            setTextIsSelectable(true)
            gravity = Gravity.CENTER
            setLineSpacing(0f, 1.3f)
        }
        noBrowser = Ui.text(this, "No browser opened. Type the link below on another device.", 14f, Ui.WARN).apply {
            visibility = View.GONE
            setLineSpacing(0f, 1.3f)
        }
        signInPage = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
            setPadding(dp(28), dp(64), dp(28), dp(32))
            addView(Ui.label(context, "Step 1 of 2", 12f, Ui.ACCENT, bold = true))
            addView(Ui.text(context, "Join your Tailscale network", 30f, Ui.TEXT, 500), lp(top = 10))
            addView(Ui.text(
                context,
                "Sign in here in the browser, or on another device with the code or the link." +
                    " This screen moves on by itself once the $deviceWord is approved.",
                15f, Ui.MUTED,
            ).apply { setLineSpacing(0f, 1.3f) }, lp(top = 10))
            addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER
                background = Ui.pressable(context, Ui.ACCENT, 0xFFFF7A45.toInt())
                isClickable = true
                addView(Ui.text(context, "Open in browser", 16f, QR_INK, 600))
                addView(Ui.icon(context, R.drawable.ic_arrow_up_right, QR_INK, 18f).apply {
                    (layoutParams as LinearLayout.LayoutParams).marginStart = dp(8)
                })
                setOnClickListener {
                    val opened = runCatching { startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse(shownAuthUrl))) }
                    opened.exceptionOrNull()?.let { Log.w(TAG, "no browser for the sign-in link", it) }
                    noBrowser.visibility = if (opened.isSuccess) View.GONE else View.VISIBLE
                }
            }, LinearLayout.LayoutParams(Ui.MATCH, dp(56)).apply { topMargin = dp(32) })
            addView(noBrowser, lp(top = 12))
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                gravity = Gravity.CENTER_HORIZONTAL
                background = Ui.box(context, Ui.SURFACE)
                setPadding(dp(24), dp(24), dp(24), dp(24))
                addView(FrameLayout(context).apply {
                    background = Ui.box(context, QR_PAPER)
                    setPadding(dp(8), dp(8), dp(8), dp(8))
                    addView(qr, FrameLayout.LayoutParams(dp(180), dp(180)))
                })
                addView(link, LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP).apply { topMargin = dp(16) })
            }, lp(top = 24))
            addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER
                addView(View(context).apply { setBackgroundColor(Ui.WARN) }, LinearLayout.LayoutParams(dp(8), dp(8)))
                addView(Ui.label(context, "Waiting for sign-in…", 13f, Ui.MUTED, caps = false), LinearLayout.LayoutParams(Ui.WRAP, Ui.WRAP).apply { marginStart = dp(8) })
            }, lp(top = 32))
        }

        // ---- the list ----
        netLine = Ui.label(this, "", 12f, Ui.MUTED)
        status = Ui.Banner(this)
        updateTitle = Ui.text(this, "", 14f, Ui.TEXT, 500)
        updateFrom = Ui.label(this, "", 12f, Ui.MUTED)
        updateFill = View(this).apply { setBackgroundColor(Ui.ACCENT) }
        updateRest = View(this)
        updateCard = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
            background = Ui.box(context, Ui.SURFACE)
            setPadding(dp(14), dp(14), dp(14), dp(14))
            addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(updateTitle, LinearLayout.LayoutParams(0, Ui.WRAP, 1f))
                addView(updateFrom)
            })
            addView(LinearLayout(context).apply {
                background = Ui.box(context, Ui.LINE, radius = 2f)
                addView(updateFill, LinearLayout.LayoutParams(0, Ui.MATCH, 0f))
                addView(updateRest, LinearLayout.LayoutParams(0, Ui.MATCH, 100f))
            }, LinearLayout.LayoutParams(Ui.MATCH, dp(4)).apply { topMargin = dp(10) })
            addView(Ui.label(context, "The app closes to install. Open it again afterwards.", 12f, Ui.MUTED, caps = false).apply {
                setLineSpacing(0f, 1.25f)
            }, lp(top = 10))
        }
        readyLabel = Ui.label(this, "01 — Ready to open", 12f, Ui.MUTED, bold = true)
        ready = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = Ui.box(context, Ui.SURFACE)
            clipToOutline = true
        }
        others = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = Ui.box(context, 0, Ui.LINE)
            setPadding(dp(16), dp(14), dp(16), dp(14))
            isClickable = true
            setOnClickListener {
                othersOpen = !othersOpen
                lastStatus?.let { render(it) }
            }
        }
        extras.addAll(extraButtons())
        for (b in extras) {
            b.visibility = View.GONE
            b.isAllCaps = false
            b.typeface = Ui.sans(this, 500)
            b.setTextColor(Ui.TEXT)
            b.textSize = 15f
            b.stateListAnimator = null
            b.background = Ui.pressable(this, Ui.SURFACE, Ui.SURFACE2, Ui.LINE)
        }
        footer = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            visibility = View.INVISIBLE
            addView(Ui.text(context, "Sign out", 14f, Ui.ERR, 500).apply {
                setPadding(0, dp(12), dp(24), dp(12))
                setOnClickListener { thread { runCatching { Tsbridge.logout() } } }
            })
            addView(View(context), LinearLayout.LayoutParams(0, 1, 1f))
            addView(Ui.label(context, "v$version", 12f, Ui.FAINT).apply {
                setPadding(dp(24), dp(12), 0, dp(12))
                setOnClickListener { checkForUpdate(install = false, quiet = false) }
            })
        }
        listPage = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(20), dp(32), dp(20), dp(8))
            addView(Ui.text(context, "Your computers", 32f, Ui.TEXT, 500))
            addView(netLine, lp(top = 6))
            addView(status, lp(top = 24))
            addView(updateCard, lp(top = 24))
            for (b in extras) addView(b, LinearLayout.LayoutParams(Ui.MATCH, dp(52)).apply { topMargin = dp(12) })
            addView(readyLabel, lp(top = 24))
            addView(ready, lp(top = 10))
            addView(others, lp(top = 24))
            addView(View(context), LinearLayout.LayoutParams(Ui.MATCH, 0, 1f))
            addView(footer, lp(top = 16))
        }

        val pages = FrameLayout(this).apply {
            addView(signInPage, FrameLayout.LayoutParams(Ui.MATCH, Ui.WRAP))
            addView(listPage, FrameLayout.LayoutParams(Ui.MATCH, Ui.MATCH))
        }
        // On a wide window (a monitor, the headset) the column stays phone-sized.
        val column = FrameLayout(this).apply {
            addView(pages, FrameLayout.LayoutParams(minOf(resources.displayMetrics.widthPixels, dp(480)), Ui.MATCH, Gravity.CENTER_HORIZONTAL))
        }
        return ScrollView(this).apply {
            setBackgroundColor(Ui.BG)
            isFillViewport = true
            addView(column, FrameLayout.LayoutParams(Ui.MATCH, Ui.MATCH))
            // Keep clear of the status bar, camera cutout and gesture bar.
            setOnApplyWindowInsetsListener { v, insets ->
                val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
                v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
                insets
            }
        }
    }

    private fun lp(top: Int = 0) = LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP).apply { topMargin = dp(top) }

    private fun qrBitmap(content: String, size: Int = 540): Bitmap {
        val bits = QRCodeWriter().encode(content, BarcodeFormat.QR_CODE, size, size, mapOf(EncodeHintType.MARGIN to 1))
        val pixels = IntArray(size * size) { if (bits[it % size, it / size]) QR_INK else QR_PAPER }
        return Bitmap.createBitmap(pixels, size, size, Bitmap.Config.ARGB_8888)
    }

    private fun dp(v: Int) = Ui.dp(this, v)

    private companion object {
        const val TAG = "unafk"
        const val HOST_PORT = 47800L
        const val SSH_PORT = 22L
        const val QR_INK = 0xFF0A0B0D.toInt()
        const val QR_PAPER = 0xFFE9EAEC.toInt()
    }
}
