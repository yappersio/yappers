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
import android.widget.Chronometer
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
    /** The caller's name, for the answered call's title; absent when names are hidden. */
    const val NAME = "lockedCallName"
    /** On MainActivity's intent: the call the user accepted on the lock screen, after unlocking. */
    const val ANSWER = "lockedCallAnswer"
    @Volatile private var current: WeakReference<LockedCallActivity>? = null
    private const val PREFS = "hub-lock"
    /** The ring of `callId` stopped: an unanswered screen goes (and its lock-screen flags with it). */
    fun endFor(callId: String) { current?.get()?.let { screen -> screen.runOnUiThread { if (screen.callId == callId && !screen.answered) screen.close() } } }
    /** The call `callId` is over: an answered screen goes too. */
    fun callEnded(callId: String) { current?.get()?.let { screen -> screen.runOnUiThread { if (screen.callId == callId) screen.close() } } }
    /** Rust's Lock setting "Ask to unlock for incoming calls" (mirrored here; default on). */
    fun setCallsRequireUnlock(context: Context, value: Boolean) {
      context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean("callsRequireUnlock", value).apply()
    }
    private fun callsRequireUnlock(context: Context) =
      context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean("callsRequireUnlock", true)
    /**
     * Whether this screen holds an answered call on the lock screen and is in front: only then may
     * the call's audio start while the app itself is behind the keyguard (`AndroidAudioPlugin`).
     * Never while it only rings, after the call ended, or for an unvalidated start.
     */
    fun holdsAnsweredCall(): Boolean = current?.get()?.let { it.answered && it.inFront && !it.isFinishing } == true
  }
  private var callId = ""
  private var token = ""
  private var shownOverLock = false
  private var unlocking = false
  /** Answered here, without the phone's unlock (the Lock setting allows it). */
  @Volatile private var answered = false
  @Volatile private var inFront = false
  private var muted = false
  private var speaker = false

  private external fun nativeDecline(callId: String)
  private external fun nativeAccept(callId: String)
  private external fun nativeHangUp(callId: String)
  private external fun nativeMute(callId: String, muted: Boolean)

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
    // Back closes a ringing screen; an answered call stays (it ends with Hang up or the peer).
    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) { override fun handleOnBackPressed() { if (!answered) close() } })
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

  /**
   * Unlock first; only then does the app (and its chats) come forward, on the call. When the Lock
   * setting lets calls be answered without the unlock, the call is answered here and only its
   * controls show; the app stays behind the keyguard.
   */
  private fun answer() {
    val keyguard = getSystemService(KeyguardManager::class.java)
    if (keyguard?.isKeyguardLocked == true && !callsRequireUnlock(this)) { answerHere(); return }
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

  private fun answerHere() {
    if (!AndroidNotificationEngine.ringStillValid(this, token, callId)) { close(); return }
    answered = true
    try { nativeAccept(callId) } catch (_: Throwable) { answered = false; close(); return }
    val strings = localized()
    val root = LinearLayout(this).apply {
      orientation = LinearLayout.VERTICAL; gravity = Gravity.CENTER; setBackgroundColor(Color.rgb(16, 22, 34))
      setPadding(dp(24), dp(24), dp(24), dp(24))
    }
    val name = intent.getStringExtra(NAME)?.take(80)?.takeIf { it.isNotBlank() }
    root.addView(TextView(this).apply {
      text = if (name != null) strings.getString(R.string.locked_call_with, name) else strings.getString(R.string.locked_call_in_call)
      textSize = 24f; setTextColor(Color.WHITE); gravity = Gravity.CENTER
    })
    root.addView(Chronometer(this).apply { textSize = 18f; setTextColor(Color.WHITE); gravity = Gravity.CENTER; start() })
    val controls = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER; setPadding(0, dp(32), 0, 0) }
    fun control(label: String, action: (Button) -> Unit) = Button(this).apply {
      text = label; minimumHeight = dp(56); setOnClickListener { action(this) }
    }.also { controls.addView(it, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(4); marginStart = dp(4) }) }
    control(strings.getString(R.string.voice_service_mute)) { button ->
      muted = !muted
      try { nativeMute(callId, muted) } catch (_: Throwable) { }
      button.text = strings.getString(if (muted) R.string.voice_service_unmute else R.string.voice_service_mute)
    }
    control(strings.getString(R.string.locked_call_speaker)) { button ->
      speaker = !speaker
      AndroidAudioPlugin.speakerFromLockedCall(speaker)
      button.alpha = if (speaker) 1f else 0.7f
    }.alpha = 0.7f
    control(strings.getString(R.string.voice_service_end)) {
      try { nativeHangUp(callId) } catch (_: Throwable) { }
      close()
    }
    root.addView(controls)
    setContentView(root)
  }

  private fun close() {
    answered = false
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

  override fun onResume() { super.onResume(); inFront = true }
  override fun onPause() { inFront = false; super.onPause() }

  override fun onStop() {
    // Leaving a ringing screen (the screen went off, Home) closes it; an answered call keeps it,
    // so the screen shows the call again over the lock and the call ends only by Hang up or Rust.
    super.onStop()
    if (!isFinishing && !unlocking && !answered) close()
  }

  private fun localized(): Context {
    val locale = getSharedPreferences("voice_ui", MODE_PRIVATE).getString("locale", null)
    return if (locale == "en" || locale == "tr") createConfigurationContext(Configuration(resources.configuration).apply { setLocale(Locale.forLanguageTag(locale)) }) else this
  }
  private fun dp(value: Int) = (value * resources.displayMetrics.density).toInt()
}
