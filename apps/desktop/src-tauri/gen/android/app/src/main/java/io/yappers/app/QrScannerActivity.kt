package io.yappers.app

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.os.Bundle
import android.view.TextureView
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.enableEdgeToEdge
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.lang.ref.WeakReference

/** A private, foreground-only camera screen. The decoder never performs an account action. */
class QrScannerActivity : ComponentActivity() {
  private lateinit var preview: TextureView
  private var camera: Camera2QrSession? = null
  private var resumed = false
  private var completed = false
  private var operation = ""
  private val permission = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
    if (granted) startIfReady() else complete(null, "qr_permission_denied")
  }
  override fun onCreate(state: Bundle?) {
    enableEdgeToEdge(); super.onCreate(state)
    operation = intent.getStringExtra(OPERATION) ?: ""
    if (operation != activeOperation || cancelled) { complete(null, null); return }
    current = WeakReference(this)
    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() { complete(null, null) }
    })
    val surface = color("surface", themeColor(android.R.attr.colorBackground))
    val text = color("text", themeColor(android.R.attr.textColorPrimary))
    window.statusBarColor = surface; window.navigationBarColor = surface
    val root = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setBackgroundColor(surface) }
    val header = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; gravity = android.view.Gravity.CENTER_VERTICAL }
    val title = TextView(this).apply { this.text = label("title"); textSize = 18f; setTextColor(text); setTypeface(typeface, android.graphics.Typeface.BOLD) }
    val back = Button(this).apply { this.text = label("cancel"); minimumHeight = dp(48); setOnClickListener { complete(null, null) } }
    header.addView(title, LinearLayout.LayoutParams(0, dp(56), 1f)); header.addView(back)
    root.addView(header, LinearLayout.LayoutParams(-1, dp(56)))
    root.addView(TextView(this).apply { this.text = label("hint"); textSize = 15f; setTextColor(text); setPadding(0, dp(8), 0, dp(16)) })
    preview = TextureView(this)
    root.addView(preview, LinearLayout.LayoutParams(-1, 0, 1f))
    ViewCompat.setOnApplyWindowInsetsListener(root) { _, insets ->
      val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
      root.setPadding(bars.left + dp(16), bars.top, bars.right + dp(16), bars.bottom + dp(16)); insets
    }
    setContentView(root)
    WindowInsetsControllerCompat(window, root).apply {
      isAppearanceLightStatusBars = intent.getBooleanExtra("lightBars", false)
      isAppearanceLightNavigationBars = intent.getBooleanExtra("lightBars", false)
    }
    preview.surfaceTextureListener = object : TextureView.SurfaceTextureListener {
      override fun onSurfaceTextureAvailable(texture: android.graphics.SurfaceTexture, width: Int, height: Int) { startIfReady() }
      override fun onSurfaceTextureSizeChanged(texture: android.graphics.SurfaceTexture, width: Int, height: Int) { camera?.stop(); camera = null; startIfReady() }
      override fun onSurfaceTextureDestroyed(texture: android.graphics.SurfaceTexture): Boolean { camera?.stop(); camera = null; return true }
      override fun onSurfaceTextureUpdated(texture: android.graphics.SurfaceTexture) {}
    }
    if (ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) permission.launch(Manifest.permission.CAMERA)
  }
  override fun onResume() { super.onResume(); resumed = true; startIfReady() }
  override fun onPause() { resumed = false; camera?.stop(); camera = null; super.onPause() }
  override fun onDestroy() { camera?.stop(); camera = null; if (current?.get() === this) current = null; super.onDestroy() }
  private fun startIfReady() {
    if (!resumed || completed || cancelled || operation != activeOperation || !::preview.isInitialized || !preview.isAvailable || camera != null) return
    if (ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) return
    camera = Camera2QrSession(this, preview, { complete(it, null) }, { complete(null, it) }).also { it.start(preview.surfaceTexture!!) }
  }
  private fun complete(value: String?, error: String?) {
    if (completed) return
    completed = true; camera?.stop(); camera = null
    setResult(Activity.RESULT_OK, Intent().putExtra(OPERATION, operation).putExtra("text", value).putExtra("error", error))
    finish()
  }
  private fun label(key: String): String = intent.getStringExtra(key) ?: ""
  private fun dp(value: Int) = (value * resources.displayMetrics.density).toInt()
  private fun themeColor(attribute: Int): Int = obtainStyledAttributes(intArrayOf(attribute)).let { values -> try { values.getColor(0, Color.BLACK) } finally { values.recycle() } }
  private fun color(key: String, fallback: Int): Int {
    val value = intent.getStringExtra(key) ?: return fallback
    if (!value.matches(Regex("#[A-Fa-f0-9]{6}([A-Fa-f0-9]{2})?"))) return fallback
    return try { Color.parseColor(value) } catch (_: IllegalArgumentException) { fallback }
  }
  companion object {
    const val OPERATION = "qrOperation"
    @Volatile private var activeOperation: String? = null
    @Volatile private var cancelled = false
    private var current: WeakReference<QrScannerActivity>? = null
    fun prepare(operation: String) { activeOperation = operation; cancelled = false }
    fun cancel(operation: String) {
      if (activeOperation != operation) return
      cancelled = true
      current?.get()?.let { screen -> screen.runOnUiThread { screen.complete(null, null) } }
    }
    fun clear(operation: String) { if (activeOperation == operation) { activeOperation = null; current = null } }
  }
}
