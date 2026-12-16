package dev.unafk

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.StateListDrawable
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import dev.unafk.shared.R
import java.util.Locale

/**
 * The look both apps share: colours, the two typefaces, and the few building
 * blocks every screen is made of (labels, banners, device rows, switches).
 * Everything is plain views built in code.
 */
object Ui {
    const val BG = 0xFF121212.toInt()
    const val SURFACE = 0xFF1C1C1C.toInt()
    const val SURFACE2 = 0xFF272727.toInt()
    const val LINE = 0xFF2F2F2F.toInt()
    const val EDGE = 0xFF3A3A38.toInt()
    const val TEXT = 0xFFEDEDEA.toInt()
    const val MUTED = 0xFF8E8E8A.toInt()
    const val FAINT = 0xFF5E5E5B.toInt()
    const val ACCENT = 0xFFFF5C1A.toInt()
    const val OK = 0xFF8BD15A.toInt()
    const val WARN = 0xFFFFC81F.toInt()
    const val ERR = 0xFFFF4B3E.toInt()
    const val INK = 0xFF121212.toInt()

    const val MATCH = LinearLayout.LayoutParams.MATCH_PARENT
    const val WRAP = LinearLayout.LayoutParams.WRAP_CONTENT

    private val faces = HashMap<String, Typeface>()

    /** Inter Tight at [weight]; the system's sans-serif if the font cannot be loaded. */
    fun sans(c: Context, weight: Int = 400): Typeface = synchronized(faces) {
        faces.getOrPut("s$weight") {
            runCatching {
                Typeface.Builder(c.assets, "fonts/intertight.ttf").setFontVariationSettings("'wght' $weight").build()
            }.getOrNull() ?: Typeface.create(Typeface.SANS_SERIF, weight, false)
        }
    }

    /** IBM Plex Mono. */
    fun mono(c: Context, bold: Boolean = false): Typeface = synchronized(faces) {
        faces.getOrPut("m$bold") {
            runCatching {
                Typeface.createFromAsset(c.assets, if (bold) "fonts/plexmono_semibold.ttf" else "fonts/plexmono.ttf")
            }.getOrDefault(Typeface.MONOSPACE)
        }
    }

    fun dp(c: Context, v: Float): Int = (v * c.resources.displayMetrics.density + 0.5f).toInt()
    fun dp(c: Context, v: Int): Int = dp(c, v.toFloat())

    fun alpha(color: Int, a: Int): Int = (color and 0x00FFFFFF) or (a shl 24)

    /** Running text and headings. */
    fun text(c: Context, s: String, sp: Float, color: Int = TEXT, weight: Int = 400) = TextView(c).apply {
        text = s
        textSize = sp
        setTextColor(color)
        typeface = sans(c, weight)
        letterSpacing = if (sp >= 22f) -0.035f else -0.012f
        includeFontPadding = false
    }

    /** Small monospaced text: section labels, meta lines, key caps. Upper case unless [caps] is false. */
    fun label(c: Context, s: String, sp: Float = 12f, color: Int = MUTED, bold: Boolean = false, caps: Boolean = true) = TextView(c).apply {
        text = if (caps) s.uppercase(Locale.ROOT) else s
        textSize = sp
        setTextColor(color)
        typeface = mono(c, bold)
        letterSpacing = if (caps) 0.05f else 0f
        includeFontPadding = false
    }

    fun box(c: Context, fill: Int, stroke: Int = 0, radius: Float = 4f, dashed: Boolean = false) = GradientDrawable().apply {
        setColor(fill)
        cornerRadius = radius * c.resources.displayMetrics.density
        if (stroke != 0) {
            if (dashed) setStroke(dp(c, 1), stroke, dp(c, 4).toFloat(), dp(c, 3).toFloat()) else setStroke(dp(c, 1), stroke)
        }
    }

    /** A background that lights up under the pointer and while pressed. */
    fun pressable(c: Context, fill: Int, lit: Int = SURFACE2, stroke: Int = 0, radius: Float = 4f): Drawable = StateListDrawable().apply {
        addState(intArrayOf(android.R.attr.state_pressed), box(c, lit, stroke, radius))
        addState(intArrayOf(android.R.attr.state_hovered), box(c, lit, stroke, radius))
        addState(intArrayOf(), box(c, fill, stroke, radius))
    }

    fun icon(c: Context, res: Int, tint: Int, size: Float = 20f) = ImageView(c).apply {
        setImageResource(res)
        imageTintList = ColorStateList.valueOf(tint)
        layoutParams = LinearLayout.LayoutParams(dp(c, size), dp(c, size))
    }

    fun divider(c: Context) = View(c).apply {
        setBackgroundColor(LINE)
        layoutParams = LinearLayout.LayoutParams(MATCH, dp(c, 1))
    }

    /** "01 — SCREENS" on the left and an optional note on the right, which is returned for later updates. */
    fun section(c: Context, title: String, note: String = "", noteColor: Int = MUTED): Pair<LinearLayout, TextView> {
        val right = label(c, note, 12f, noteColor, caps = false)
        val row = LinearLayout(c).apply {
            gravity = Gravity.BOTTOM
            addView(label(c, title, 12f, MUTED, bold = true), LinearLayout.LayoutParams(0, WRAP, 1f))
            addView(right)
        }
        return row to right
    }

    /** The icon for a device, guessed from its name and system. */
    fun deviceIcon(name: String, os: String): Int {
        val n = name.lowercase(Locale.ROOT)
        val o = os.lowercase(Locale.ROOT)
        return when {
            o == "android" || o == "ios" || "pixel" in n || "phone" in n -> R.drawable.ic_smartphone
            "book" in n || "mbp" in n || "mba" in n || "laptop" in n -> R.drawable.ic_laptop
            "server" in n || "nas" in n || "mini" in n || o == "linux" -> R.drawable.ic_server
            else -> R.drawable.ic_monitor
        }
    }

    enum class Tone(val color: Int) { INFO(ACCENT), GOOD(OK), WARN(Ui.WARN), BAD(ERR) }

    /** What a [Banner] says. */
    data class Notice(val tone: Tone, val icon: Int, val title: String, val body: String)

    /** One shape for every status and error: an icon, a title, a line of explanation, tinted by tone. */
    class Banner(c: Context) : LinearLayout(c) {
        private val icon = ImageView(c)
        private val title = text(c, "", 14f, TEXT, 600)
        private val body = label(c, "", 12f, MUTED, caps = false).apply { setLineSpacing(0f, 1.25f) }
        var shown: Notice? = null
            private set

        init {
            val p = dp(c, 14)
            setPadding(p, p, p, p)
            addView(icon, LayoutParams(dp(c, 20), dp(c, 20)))
            addView(LinearLayout(c).apply {
                orientation = VERTICAL
                addView(title)
                addView(body, LayoutParams(MATCH, WRAP).apply { topMargin = dp(c, 3) })
            }, LayoutParams(0, WRAP, 1f).apply { marginStart = dp(c, 12) })
            visibility = GONE
        }

        fun show(n: Notice?) {
            if (n == shown) return
            shown = n
            visibility = if (n == null) GONE else VISIBLE
            if (n == null) return
            background = box(context, alpha(n.tone.color, 0x1A), alpha(n.tone.color, 0x55), 4f)
            icon.setImageResource(n.icon)
            icon.imageTintList = ColorStateList.valueOf(n.tone.color)
            title.text = n.title
            body.text = n.body
            body.visibility = if (n.body.isEmpty()) GONE else VISIBLE
        }
    }

    /** A device in a list: icon in a square, name, a small line under it, and something at the right end. */
    class DeviceRow(c: Context) : LinearLayout(c) {
        private val glyph = ImageView(c)
        private val glyphBox = FrameLayout(c)
        val name = text(c, "", 16f, TEXT, 500)
        val meta = label(c, "", 12f, MUTED)
        private val trail = FrameLayout(c)

        init {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(c, 16), 0, dp(c, 16), 0)
            minimumHeight = dp(c, 68)
            glyphBox.addView(glyph, FrameLayout.LayoutParams(dp(c, 24), dp(c, 24), Gravity.CENTER))
            addView(glyphBox, LayoutParams(dp(c, 40), dp(c, 40)))
            addView(LinearLayout(c).apply {
                orientation = VERTICAL
                addView(name)
                addView(meta, LayoutParams(WRAP, WRAP).apply { topMargin = dp(c, 3) })
            }, LayoutParams(0, WRAP, 1f).apply { marginStart = dp(c, 14); marginEnd = dp(c, 8) })
            addView(trail)
        }

        fun set(icon: Int, title: String, line: String, lineColor: Int = MUTED, current: Boolean = false, dim: Boolean = false) {
            glyph.setImageResource(icon)
            glyph.imageTintList = ColorStateList.valueOf(if (current) 0xFF161616.toInt() else TEXT)
            glyphBox.background = box(context, if (current) ACCENT else SURFACE2, if (current) ACCENT else EDGE, 2f)
            name.text = title
            meta.text = line.uppercase(Locale.ROOT)
            meta.setTextColor(lineColor)
            alpha = if (dim) 0.45f else 1f
        }

        /** A word at the right end, such as VIEWING. */
        fun tag(word: String, color: Int) {
            trail.removeAllViews()
            trail.addView(label(context, word, 12f, color, bold = true))
        }

        /** A small square light at the right end. */
        fun dot(color: Int) {
            trail.removeAllViews()
            trail.addView(View(context).apply { setBackgroundColor(color) }, FrameLayout.LayoutParams(dp(context, 8), dp(context, 8)))
        }

        fun chevron() {
            trail.removeAllViews()
            trail.addView(icon(context, R.drawable.ic_chevron_right, MUTED, 18f))
        }

        /** A small outlined button before whatever is at the right end, such as Terminal. */
        fun button(word: String, onClick: () -> Unit) {
            val old = (0 until trail.childCount).map { trail.getChildAt(it) }
            trail.removeAllViews()
            trail.addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(label(context, word, 12f, TEXT, bold = true).apply {
                    gravity = Gravity.CENTER
                    setPadding(dp(context, 10), 0, dp(context, 10), 0)
                    background = pressable(context, 0, SURFACE2, EDGE)
                    isClickable = true
                    setOnClickListener { onClick() }
                }, LayoutParams(WRAP, dp(context, 32)))
                for (v in old) addView(v, LayoutParams(WRAP, WRAP).apply { marginStart = dp(context, 12) })
            })
        }
    }

    /** An on/off switch: a small box with a square knob. */
    class Toggle(c: Context) : View(c) {
        var on = false
            set(v) { field = v; invalidate() }
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        private val r = RectF()

        override fun onMeasure(w: Int, h: Int) = setMeasuredDimension(dp(context, 34), dp(context, 18))

        override fun onDraw(canvas: Canvas) {
            val d = resources.displayMetrics.density
            r.set(0.5f * d, 0.5f * d, width - 0.5f * d, height - 0.5f * d)
            paint.style = Paint.Style.FILL
            paint.color = if (on) ACCENT else SURFACE2
            canvas.drawRoundRect(r, 2 * d, 2 * d, paint)
            if (!on) {
                paint.style = Paint.Style.STROKE
                paint.strokeWidth = d
                paint.color = EDGE
                canvas.drawRoundRect(r, 2 * d, 2 * d, paint)
                paint.style = Paint.Style.FILL
            }
            val left = if (on) width - 16 * d else 2 * d
            r.set(left, 2 * d, left + 14 * d, 16 * d)
            paint.color = if (on) 0xFF161616.toInt() else MUTED
            canvas.drawRoundRect(r, d, d, paint)
        }
    }

    /**
     * A computer's screens drawn the way they are arranged, the shown one in
     * orange. A tap on a screen picks it.
     */
    class ScreenMap(c: Context, private val mini: Boolean = false) : View(c) {
        /** One screen: where it is in the computer's arrangement, and its name. */
        class Tile(val x: Float, val y: Float, val w: Float, val h: Float, val name: String)

        var tiles: List<Tile> = emptyList()
            set(v) { field = v; invalidate() }
        var current = -1
            set(v) { field = v; invalidate() }
        var onPick: (Int) -> Unit = {}

        private val rects = ArrayList<RectF>()
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        private val number = Paint(Paint.ANTI_ALIAS_FLAG).apply { typeface = sans(c, 600) }
        private val name = Paint(Paint.ANTI_ALIAS_FLAG).apply { typeface = mono(c); letterSpacing = 0.05f }

        override fun onDraw(canvas: Canvas) {
            val d = resources.displayMetrics.density
            val sd = resources.displayMetrics.scaledDensity
            if (!mini) {
                paint.style = Paint.Style.FILL
                paint.color = EDGE
                var y = 10 * d
                while (y < height) {
                    var x = 10 * d
                    while (x < width) {
                        canvas.drawRect(x, y, x + 2 * d, y + 2 * d, paint)
                        x += 20 * d
                    }
                    y += 20 * d
                }
            }
            rects.clear()
            if (tiles.isEmpty()) return
            val minX = tiles.minOf { it.x }
            val minY = tiles.minOf { it.y }
            val bw = tiles.maxOf { it.x + it.w } - minX
            val bh = tiles.maxOf { it.y + it.h } - minY
            val padX = (if (mini) 0f else 24f) * d
            val padY = (if (mini) 0f else 16f) * d
            // One screen alone should not fill the whole card.
            val scale = minOf((width - 2 * padX) / bw, (height - 2 * padY) / bh, (if (mini) 0.06f else 0.09f) * d)
            val left = if (mini) 0f else (width - bw * scale) / 2
            val top = (height - bh * scale) / 2
            val gap = (if (mini) 3f else 6f) * d
            number.textSize = (if (mini) 12f else 16f) * sd
            name.textSize = 10f * sd
            val inset = (if (mini) 6f else 8f) * d
            for ((i, t) in tiles.withIndex()) {
                val r = RectF(
                    left + (t.x - minX) * scale + gap / 2, top + (t.y - minY) * scale + gap / 2,
                    left + (t.x - minX + t.w) * scale - gap / 2, top + (t.y - minY + t.h) * scale - gap / 2,
                )
                rects.add(r)
                val on = i == current
                paint.style = Paint.Style.FILL
                paint.color = if (on) ACCENT else SURFACE2
                canvas.drawRoundRect(r, 2 * d, 2 * d, paint)
                if (!on) {
                    paint.style = Paint.Style.STROKE
                    paint.strokeWidth = d
                    paint.color = if (mini) LINE else EDGE
                    canvas.drawRoundRect(r, 2 * d, 2 * d, paint)
                }
                number.color = if (on) INK else if (mini) MUTED else TEXT
                name.color = if (on) INK else MUTED
                val label = t.name.uppercase(Locale.ROOT)
                val named = !mini && r.height() > 46 * d && name.measureText(label) < r.width() - 2 * inset
                val base = r.bottom - inset - (if (named) 14 * d else 0f)
                canvas.drawText((i + 1).toString(), r.left + inset, base, number)
                if (named) canvas.drawText(label, r.left + inset, r.bottom - inset, name)
            }
        }

        override fun onTouchEvent(ev: MotionEvent): Boolean {
            if (ev.actionMasked == MotionEvent.ACTION_UP) {
                val i = rects.indexOfFirst { it.contains(ev.x, ev.y) }
                if (i >= 0) onPick(i)
            }
            return true
        }
    }
}
