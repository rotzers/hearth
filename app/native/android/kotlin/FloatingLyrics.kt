package io.github.rotzers.hearth

import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.graphics.PixelFormat
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.provider.Settings
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.WindowManager
import android.widget.LinearLayout
import android.widget.TextView
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import kotlin.math.abs

/**
 * Lyrics floating over other apps (needs "Display over other apps").
 *
 * The Dart side (lib/src/floating_lyrics.dart) pushes the current and next line; this only
 * draws them. Drag to move (position is remembered), double-tap to open the app, long-press to
 * close. "Locked" lets touches pass through to the app underneath.
 */
object FloatingLyrics : MethodChannel.MethodCallHandler {
    private const val CHANNEL = "io.github.rotzers/floating_lyrics"
    private const val PREFS = "floating_lyrics"

    // Android 12+ only lets touches pass through an overlay that is at most 80 % opaque.
    private const val LOCKED_ALPHA = 0.8f

    private lateinit var app: Context
    private var channel: MethodChannel? = null
    private var root: LinearLayout? = null
    private var current: TextView? = null
    private var next: TextView? = null
    private var params: WindowManager.LayoutParams? = null
    private var locked = false

    fun register(engine: FlutterEngine, context: Context) {
        app = context.applicationContext
        channel = MethodChannel(engine.dartExecutor.binaryMessenger, CHANNEL).also {
            it.setMethodCallHandler(this)
        }
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "canDraw" -> result.success(Settings.canDrawOverlays(app))
            "requestPermission" -> {
                val intent = Intent(
                    Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                    Uri.parse("package:${app.packageName}"),
                ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                app.startActivity(intent)
                result.success(null)
            }
            "show" -> result.success(show())
            "hide" -> {
                hide()
                result.success(null)
            }
            "update" -> {
                update(call.argument<String>("line").orEmpty(), call.argument<String>("next").orEmpty())
                result.success(null)
            }
            "setLocked" -> {
                setLocked(call.argument<Boolean>("locked") ?: false)
                result.success(null)
            }
            else -> result.notImplemented()
        }
    }

    private val windowManager get() = app.getSystemService(Context.WINDOW_SERVICE) as WindowManager

    private fun dp(v: Float) = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v, app.resources.displayMetrics)

    private fun show(): Boolean {
        if (root != null) return true
        if (!Settings.canDrawOverlays(app)) return false

        val line = TextView(app).apply {
            setTextColor(0xFFFFFFFF.toInt())
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 18f)
            paint.isFakeBoldText = true
            gravity = Gravity.CENTER
            maxLines = 2
            ellipsize = TextUtils.TruncateAt.END
            setShadowLayer(dp(3f), 0f, dp(1f), 0xCC000000.toInt())
        }
        val upcoming = TextView(app).apply {
            setTextColor(0xB3FFFFFF.toInt())
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            gravity = Gravity.CENTER
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
        }
        val box = LinearLayout(app).apply {
            orientation = LinearLayout.VERTICAL
            val pad = dp(12f).toInt()
            setPadding(pad, pad / 2, pad, pad / 2)
            background = GradientDrawable().apply {
                cornerRadius = dp(18f)
                setColor(0xB3101218.toInt())
            }
            addView(line)
            addView(upcoming)
        }

        val prefs = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val width = (app.resources.displayMetrics.widthPixels * 0.9f).toInt()
        val lp = WindowManager.LayoutParams(
            width,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = prefs.getInt("x", (app.resources.displayMetrics.widthPixels - width) / 2)
            y = prefs.getInt("y", dp(96f).toInt())
        }

        attachTouch(box, lp)
        windowManager.addView(box, lp)
        root = box
        current = line
        next = upcoming
        params = lp
        setLocked(locked)
        return true
    }

    private fun hide() {
        root?.let { runCatching { windowManager.removeView(it) } }
        root = null
        current = null
        next = null
        params = null
    }

    private fun update(line: String, upcoming: String) {
        current?.text = line
        next?.text = upcoming
        next?.visibility = if (upcoming.isEmpty()) View.GONE else View.VISIBLE
    }

    private fun setLocked(value: Boolean) {
        locked = value
        val lp = params ?: return
        val view = root ?: return
        lp.flags = if (value) {
            lp.flags or WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
        } else {
            lp.flags and WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE.inv()
        }
        lp.alpha = if (value) LOCKED_ALPHA else 1f
        windowManager.updateViewLayout(view, lp)
    }

    @SuppressLint("ClickableViewAccessibility")
    private fun attachTouch(view: View, lp: WindowManager.LayoutParams) {
        val slop = ViewConfiguration.get(app).scaledTouchSlop
        val longPress = ViewConfiguration.getLongPressTimeout().toLong()
        val doubleTap = ViewConfiguration.getDoubleTapTimeout().toLong()
        var startX = 0f
        var startY = 0f
        var originX = 0
        var originY = 0
        var moved = false
        var lastTap = 0L
        val closeOnHold = Runnable {
            hide()
            channel?.invokeMethod("closed", null)
        }

        view.setOnTouchListener { v, e ->
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    startX = e.rawX
                    startY = e.rawY
                    originX = lp.x
                    originY = lp.y
                    moved = false
                    v.postDelayed(closeOnHold, longPress)
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = e.rawX - startX
                    val dy = e.rawY - startY
                    if (!moved && (abs(dx) > slop || abs(dy) > slop)) {
                        moved = true
                        v.removeCallbacks(closeOnHold)
                    }
                    if (moved && root != null) {
                        lp.x = originX + dx.toInt()
                        lp.y = originY + dy.toInt()
                        windowManager.updateViewLayout(v, lp)
                    }
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    v.removeCallbacks(closeOnHold)
                    if (moved) {
                        app.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                            .putInt("x", lp.x).putInt("y", lp.y).apply()
                    } else if (e.actionMasked == MotionEvent.ACTION_UP) {
                        val now = e.eventTime
                        if (now - lastTap < doubleTap) {
                            app.packageManager.getLaunchIntentForPackage(app.packageName)
                                ?.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT)
                                ?.let { app.startActivity(it) }
                            lastTap = 0
                        } else {
                            lastTap = now
                        }
                    }
                }
            }
            true
        }
    }
}
