package io.yappers.app

import android.app.KeyguardManager
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.view.WindowManager
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import java.lang.ref.WeakReference
import java.util.Locale

/**
 * The only screen Yappers shows over the phone's lock screen (security review F1): an incoming
 * call's caller line, Decline and Answer, nothing of the chat. It is not exported and is shown
 * over the keyguard only after the intent's app-owned ring receipt is checked and that call still
 * rings; any other start finishes at once without touching a window flag. Answer asks the system
 * to unlock first (`requestDismissKeyguard`) and then opens the app on the call; Decline declines
 * it in Rust. It finishes when the ring ends (Rust cancels the ring), so the lock-screen flags
 * never outlive the call.
 */
class LockedCallActivity : ComponentActivity() {
  companion object {
    const val TOKEN = "lockedCallReceipt"
    const val CALL = "lockedCallId"
    const val TITLE = "lockedCallTitle"
    const val BODY = "lockedCallBody"
    /** On MainActivity's intent: the call the user accepted on the lock screen, after unlocking. */
    const val ANSWER = "lockedCallAnswer"
    @Volatile private var current: WeakReference<LockedCallActivity>? = null
    /** The ring of `callId` ended: the screen goes (and its lock-screen flags with it). */
    fun endFor(callId: String) { current?.get()?.let { screen -> screen.runOnUiThread { if (screen.callId == callId) screen.close() } } }
  }
  private var callId = ""
  private var token = ""
  private var shownOverLock = false
  private var unlocking = false

  private external fun nativeDecline(callId: String)

  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    token = intent.getStringExtra(TOKEN) ?: ""
    callId = intent.getStringExtra(CALL) ?: ""
    // Validate first: an invalid, stale or forged start changes no flag and shows nothing.
    if (!AndroidNotificationEngine.ringStillValid(this, token, callId)) { finish(); return }
    current = WeakReference(this)
    // Not locked (a heads-up tapped on an unlocked phone): straight to the app, nothing over a lock.
    if (getSystemService(KeyguardManager::class.java)?.isKeyguardLocked != true) { openCall(answer = false); return }
    if (Build.VERSION.SDK_INT >= 27) { setShowWhenLocked(true); setTurnScreenOn(true) }
    else @Suppress("DEPRECATION") window.addFlags(WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED or WindowManager.LayoutParams.FLAG_TURN_SCREEN_ON)
    shownOverLock = true
    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) { override fun handleOnBackPressed() { close() } })
    val strings = localized()
    val root = LinearLayout(this).apply {
      orientation = LinearLayout.VERTICAL; gravity = Gravity.CENTER; setBackgroundColor(Color.rgb(16, 22, 34))
      setPadding(dp(24), dp(24), dp(24), dp(24))
    }
    fun line(text: String, size: Float) = TextView(this).apply {
      this.text = text; textSize = size; setTextColor(Color.WHITE); gravity = Gravity.CENTER; setPadding(0, dp(8), 0, dp(8))
    }
    root.addView(line(intent.getStringExtra(TITLE)?.take(120) ?: strings.getString(R.string.locked_call_title), 24f))
    root.addView(line(intent.getStringExtra(BODY)?.take(240) ?: "", 16f))
    val buttons = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER; setPadding(0, dp(32), 0, 0) }
    buttons.addView(Button(this).apply {
      text = strings.getString(R.string.locked_call_decline); minimumHeight = dp(56); minimumWidth = dp(140)
      setOnClickListener { decline() }
    }, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
    buttons.addView(Button(this).apply {
      text = strings.getString(R.string.locked_call_answer); minimumHeight = dp(56); minimumWidth = dp(140)
      setOnClickListener { answer() }
    }, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginStart = dp(8) })
    root.addView(buttons)
    setContentView(root)
  }

  private fun decline() {
    if (AndroidNotificationEngine.ringStillValid(this, token, callId)) {
      try { nativeDecline(callId) } catch (_: Throwable) { /* No native side yet: the ring times out. */ }
    }
    close()
  }

  /** Unlock first; only then does the app (and its chats) come forward, on the call. */
  private fun answer() {
    val keyguard = getSystemService(KeyguardManager::class.java)
    if (Build.VERSION.SDK_INT >= 26 && keyguard?.isKeyguardLocked == true) {
      unlocking = true
      keyguard.requestDismissKeyguard(this, object : KeyguardManager.KeyguardDismissCallback() {
        override fun onDismissSucceeded() { unlocking = false; openCall(answer = true) }
        override fun onDismissCancelled() { unlocking = false }
        override fun onDismissError() { unlocking = false }
      })
    } else openCall(answer = true)
  }

  /** Opens the app on the call; `answer` (Accept, after the unlock) accepts it there at once. */
  private fun openCall(answer: Boolean) {
    if (AndroidNotificationEngine.ringStillValid(this, token, callId)) {
      startActivity(Intent(this, MainActivity::class.java).apply {
        action = AndroidNotificationEngine.TAP_ACTION
        putExtra(AndroidNotificationEngine.TOKEN_EXTRA, token)
        if (answer) putExtra(ANSWER, callId)
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
      })
    }
    close()
  }

  private fun close() {
    if (shownOverLock) {
      if (Build.VERSION.SDK_INT >= 27) { setShowWhenLocked(false); setTurnScreenOn(false) }
      else @Suppress("DEPRECATION") window.clearFlags(WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED or WindowManager.LayoutParams.FLAG_TURN_SCREEN_ON)
      shownOverLock = false
    }
    if (current?.get() === this) current = null
    finishAndRemoveTask()
  }

  /** A newer ring replaces this one: the screen starts over and checks its receipt again. */
  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    setIntent(intent); recreate()
  }

  override fun onStop() {
    // Leaving the screen (the call ended elsewhere, the screen went off) ends it too.
    super.onStop()
    if (!isFinishing && !unlocking) close()
  }

  private fun localized(): Context {
    val locale = getSharedPreferences("voice_ui", MODE_PRIVATE).getString("locale", null)
    return if (locale == "en" || locale == "tr") createConfigurationContext(Configuration(resources.configuration).apply { setLocale(Locale.forLanguageTag(locale)) }) else this
  }
  private fun dp(value: Int) = (value * resources.displayMetrics.density).toInt()
}
