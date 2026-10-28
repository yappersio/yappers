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
 * The only screen shown over the keyguard: generic/caller text and call controls, never chats.
 * Live rings require the existing owned receipt and active notification before window flags.
 * A cold hint instead requires its own unexpired local receipt; it grants no call authority.
 * Cold Accept opens the normal app after phone unlock; app unlock and authenticated call checks
 * follow in Rust. Cold Decline only dismisses. Live calls keep the existing Lock setting and
 * may use native controls without opening the app when that setting permits it.
 */
class LockedCallActivity : ComponentActivity() {
  companion object {
    const val TOKEN = "lockedCallReceipt"
    const val CALL = "lockedCallId"
    const val VIDEO = "lockedCallVideo"
    const val TITLE = "lockedCallTitle"
    const val BODY = "lockedCallBody"
    /** The caller's name, for the answered call's title; absent when names are hidden. */
    const val NAME = "lockedCallName"
    /** On MainActivity's intent: the call the user accepted on the lock screen, after unlocking. */
    const val ANSWER = "lockedCallAnswer"
    @Volatile private var current: WeakReference<LockedCallActivity>? = null
    private const val PREFS = "hub-lock"
    internal fun endCold(token: String? = null) { current?.get()?.let { screen ->
      screen.runOnUiThread { if (screen.cold && (token == null || token == screen.token)) screen.close() }
    } }
    /** The ring of `callId` stopped: an unanswered screen goes (and its lock-screen flags with it). */
    fun endFor(callId: String) { current?.get()?.let { screen -> screen.runOnUiThread { if (screen.callId == callId && !screen.answered) screen.close() } } }
    /** The call `callId` is over: an answered screen goes too. */
    fun callEnded(callId: String) { current?.get()?.let { screen -> screen.runOnUiThread { if (screen.callId == callId) screen.close() } } }
    /**
     * Rust's answer to Accept here: the call's controls show only once it was accepted. An accept
     * that lands after the screen stopped waiting still shows the call it is.
     */
    fun answerResult(callId: String, ok: Boolean) { current?.get()?.let { screen -> screen.runOnUiThread {
      if (screen.callId != callId || screen.isFinishing) return@runOnUiThread
      if (ok && (screen.answering || !screen.answered)) { screen.answered = true; screen.showCall() }
      else if (!ok && screen.answering) screen.answerFailed()
    } } }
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
  private var cold = false
  private val expiryHandler = android.os.Handler(android.os.Looper.getMainLooper())
  private val expire = Runnable { if (cold) { ColdPushNotifications.dismiss(this, token); close() } }
  /** No answer from Rust to Accept: the ring screen comes back rather than wait forever. */
  private val answerTimeout = Runnable { if (answering) answerFailed() }
  private var callId = ""
  private var video = false
  private var token = ""
  private var shownOverLock = false
  private var unlocking = false
  /** Answered here, without the phone's unlock (the Lock setting allows it). */
  @Volatile private var answered = false
  /** Accept was sent and Rust has not answered yet: the ring's buttons wait. */
  private var answering = false
  private var ringButtons: List<Button> = emptyList()
  private var status: TextView? = null
  @Volatile private var inFront = false
  private var muted = false
  private var speaker = false

  private external fun nativeDecline(callId: String)
  private external fun nativeAccept(callId: String, video: Boolean)
  private external fun nativeHangUp(callId: String)
  private external fun nativeMute(callId: String, muted: Boolean)

  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    token = intent.getStringExtra(TOKEN) ?: ""
    callId = intent.getStringExtra(CALL) ?: ""
    cold = intent.getBooleanExtra(ColdPushNotifications.COLD, false)
    video = !cold && intent.getBooleanExtra(VIDEO, false)
    // Validate first: an invalid, stale or forged start changes no flag and shows nothing.
    if (!(if (cold) ColdPushNotifications.ringing(this, token) else AndroidNotificationEngine.ringStillValid(this, token, callId))) { finish(); return }
    current = WeakReference(this)
    // Not locked (a heads-up tapped on an unlocked phone): straight to the app, nothing over a lock.
    if (!cold && getSystemService(KeyguardManager::class.java)?.isKeyguardLocked != true) { openCall(answer = false); return }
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
    root.addView(line(if (cold) strings.getString(R.string.locked_call_title) else intent.getStringExtra(TITLE)?.take(120) ?: strings.getString(R.string.locked_call_title), 24f))
    if (!cold) root.addView(line(intent.getStringExtra(BODY)?.take(240) ?: "", 16f).also { status = it })
    val buttons = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER; setPadding(0, dp(32), 0, 0) }
    val declineButton = Button(this).apply {
      text = strings.getString(R.string.locked_call_decline); minimumHeight = dp(56); minimumWidth = dp(140)
      setOnClickListener { decline() }
    }
    buttons.addView(declineButton, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
    val answerButton = Button(this).apply {
      text = strings.getString(R.string.locked_call_answer); minimumHeight = dp(56); minimumWidth = dp(140)
      setOnClickListener { answer() }
    }
    buttons.addView(answerButton, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginStart = dp(8) })
    ringButtons = listOf(declineButton, answerButton)
    root.addView(buttons)
    setContentView(root)
    if (cold) {
      expiryHandler.postDelayed(expire, ColdPushNotifications.remaining(this, token))
      if (intent.getBooleanExtra(ColdPushNotifications.ACCEPT, false)) root.post { answer() }
    }
  }

  private fun decline() {
    if (cold) { ColdPushNotifications.dismiss(this, token); close(); return }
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
    if (cold && !ColdPushNotifications.ringing(this, token)) { close(); return }
    val keyguard = getSystemService(KeyguardManager::class.java)
    if (!cold && keyguard?.isKeyguardLocked == true && !callsRequireUnlock(this)) { answerHere(); return }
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
    if (cold) {
      if (answer && ColdPushNotifications.ringing(this, token)) startActivity(Intent(this, MainActivity::class.java)
        .setAction(ColdPushNotifications.OPEN).putExtra(AndroidNotificationEngine.TOKEN_EXTRA, token)
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP))
      close(); return
    }
    if (AndroidNotificationEngine.ringStillValid(this, token, callId)) {
      startActivity(Intent(this, MainActivity::class.java).apply {
        action = AndroidNotificationEngine.TAP_ACTION
        putExtra(AndroidNotificationEngine.TOKEN_EXTRA, token)
        if (answer) { putExtra(ANSWER, callId); putExtra(VIDEO, video) }
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
      })
    }
    close()
  }

  /**
   * Sends Accept and waits on the ring screen for Rust's answer (`answerResult`): a refused accept
   * (an old call that could not be left, a ring that ended) never shows a call. `answered` is set
   * first, so the call's audio may start while it is accepted.
   */
  private fun answerHere() {
    if (answering) return
    if (!AndroidNotificationEngine.ringStillValid(this, token, callId)) { close(); return }
    answered = true
    answering = true
    ringButtons.forEach { it.isEnabled = false }
    expiryHandler.postDelayed(answerTimeout, 10_000)
    try {
      nativeAccept(callId, video)
    } catch (_: Throwable) {
      expiryHandler.removeCallbacks(answerTimeout)
      answering = false
      answered = false
      close()
    }
  }

  /** The accept failed: the ring screen stays, says so, and can be answered again or declined. */
  private fun answerFailed() {
    expiryHandler.removeCallbacks(answerTimeout)
    answering = false
    answered = false
    if (!AndroidNotificationEngine.ringStillValid(this, token, callId)) { close(); return }
    status?.text = localized().getString(R.string.locked_call_answer_failed)
    ringButtons.forEach { it.isEnabled = true }
  }

  /** The call was accepted here: only its controls show. */
  private fun showCall() {
    expiryHandler.removeCallbacks(answerTimeout)
    answering = false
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
    expiryHandler.removeCallbacks(expire)
    expiryHandler.removeCallbacks(answerTimeout)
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

  override fun onDestroy() { expiryHandler.removeCallbacks(expire); expiryHandler.removeCallbacks(answerTimeout); super.onDestroy() }

  private fun localized(): Context {
    val locale = getSharedPreferences("voice_ui", MODE_PRIVATE).getString("locale", null)
    return if (locale == "en" || locale == "tr") createConfigurationContext(Configuration(resources.configuration).apply { setLocale(Locale.forLanguageTag(locale)) }) else this
  }
  private fun dp(value: Int) = (value * resources.displayMetrics.density).toInt()
}
