package io.yappers.app

import android.os.Bundle
import android.os.Build
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.Rect
import android.view.View
import android.net.Uri
import android.webkit.JavascriptInterface
import android.webkit.WebView
import android.webkit.WebViewClient
import android.webkit.WebChromeClient
import android.view.HapticFeedbackConstants
import androidx.activity.enableEdgeToEdge
import androidx.activity.OnBackPressedCallback
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import org.json.JSONObject
import org.json.JSONArray

class MainActivity : TauriActivity() {
  private var activeWebView: WebView? = null
  private var previewWebView: WebView? = null
  @Volatile private var insetJson = "{}"
  private var backPending = false
  private var networkMonitor: AndroidNetworkMonitor? = null
  private var fileEngine: AndroidFileEngine? = null
  private var updateEngine: AndroidUpdateEngine? = null
  private var notificationEngine: AndroidNotificationEngine? = null
  private var qrScope: AndroidQrScanScope? = null
  private var microphone: AndroidMicrophonePermission? = null
  private val pendingUrls = java.util.ArrayDeque<String>()
  private var urlOverflow = false
  /** A routed notification's slot, kept until the page can switch to it (a cold start). */
  @Volatile private var pendingRoutedSlot: String? = null
  private var lastHaptic = 0L
  /** The edges whose swipe opens a drawer; an edge not wanted is the system Back along its whole height. */
  private var leftDrawerWanted=false
  private var rightDrawerWanted=false
  @Volatile private var drawerBandJson="{}"
  private val drawerLayout=View.OnLayoutChangeListener { view,_,_,_,_,_,_,_,_ ->
    if(view===activeWebView)updateDrawerGestureRects(view as WebView)
  }
  private fun updateDrawerGestureRects(view:WebView){
    if(Build.VERSION.SDK_INT<29){drawerBandJson="{\"api\":${Build.VERSION.SDK_INT}}";return}
    if(view!==activeWebView)return
    val insets=ViewCompat.getRootWindowInsets(view)
    val density=resources.displayMetrics.density
    val bars=insets?.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
    val top=bars?.top ?: 0
    val bottom=(view.height-(bars?.bottom ?: 0)).coerceAtLeast(top)
    val height=minOf((198*density).toInt(),bottom-top)
    val start=(view.height*.42f-height/2).toInt().coerceIn(top,maxOf(top,bottom-height))
    val edge=minOf((24*density).toInt(),view.width/2)
    val enabled=(leftDrawerWanted||rightDrawerWanted)&&insets?.isVisible(WindowInsetsCompat.Type.ime())!=true&&height>0&&edge>0&&!isDestroyed
    view.systemGestureExclusionRects=if(enabled)listOfNotNull(Rect(0,start,edge,start+height).takeIf{leftDrawerWanted},
      Rect(view.width-edge,start,view.width,start+height).takeIf{rightDrawerWanted})else emptyList()
    drawerBandJson=JSONObject().put("api",Build.VERSION.SDK_INT).put("reserved",enabled)
      .put("left",leftDrawerWanted).put("right",rightDrawerWanted)
      .put("top",start/density).put("bottom",(start+height)/density).put("edge",edge/density).toString()
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    fileEngine = AndroidFileEngine(this)
    updateEngine = AndroidUpdateEngine(this)
    notificationEngine = AndroidNotificationEngine(this)
    qrScope = AndroidQrScanScope(this)
    microphone = AndroidMicrophonePermission(this)
    networkMonitor = AndroidNetworkMonitor(this, changed = {
      runOnUiThread { activeWebView?.evaluateJavascript("window.dispatchEvent(new Event('hub:mobile-network'))", null) }
    }, routed = { servers ->
      // Straight to Rust on the callback thread: the webview may be paused.
      try { nativeNetworkChanged(servers) } catch (_: UnsatisfiedLinkError) { /* Normal startup failed; no endpoint runs. */ }
    }).also { it.start() }
    acceptNotificationIntent(intent)
    acceptOpenIntent(intent)
    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        val view = activeWebView
        if (view == null || backPending) return
        val insets = ViewCompat.getRootWindowInsets(view)
        if (insets?.isVisible(WindowInsetsCompat.Type.ime()) == true) {
          WindowInsetsControllerCompat(window, view).hide(WindowInsetsCompat.Type.ime())
          return
        }
        backPending = true
        view.evaluateJavascript("(function(){if(Number(document.documentElement.dataset.mobileHistoryDepth||0)>0){window.dispatchEvent(new Event('hub:android-back'));return true;}return false;})()") { handled ->
          backPending = false
          if (handled != "true" && !isFinishing) {
            isEnabled = false
            onBackPressedDispatcher.onBackPressed()
            isEnabled = true
          }
        }
      }
    })
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    WebView.setWebContentsDebuggingEnabled(BuildConfig.DEBUG || BuildConfig.HUB_RELEASE_BENCHMARK)
    // Wry can apply its own debug setting after this callback. Reassert the
    // explicit build-variant policy once its current construction task ends.
    webView.post { WebView.setWebContentsDebuggingEnabled(BuildConfig.DEBUG || BuildConfig.HUB_RELEASE_BENCHMARK) }
    installWindowShim(webView)
    installNativeRequests(webView)
    debugPreviewUrl(intent)?.let { url -> webView.post { openDebugPreview(url) } }
  }

  private fun installWindowShim(view: WebView) {
    activeWebView?.let { previous ->
      previous.removeOnLayoutChangeListener(drawerLayout)
      if(Build.VERSION.SDK_INT>=29)previous.systemGestureExclusionRects=emptyList()
    }
    leftDrawerWanted=false
    rightDrawerWanted=false
    activeWebView = view
    view.addOnLayoutChangeListener(drawerLayout)
    view.settings.textZoom = (resources.configuration.fontScale * 100).toInt().coerceAtLeast(1)
    view.addJavascriptInterface(object {
      @JavascriptInterface fun insets(): String = insetJson
      @JavascriptInterface fun distribution(): String = BuildConfig.HUB_DISTRIBUTION
      @JavascriptInterface fun drawerBand():String=drawerBandJson
      @JavascriptInterface fun drawers(left:Boolean,right:Boolean){runOnUiThread{if(view===activeWebView){leftDrawerWanted=left;rightDrawerWanted=right;updateDrawerGestureRects(view)}}}
      @JavascriptInterface fun language(value: String) {
        val locale = NativeLocale.resolve(value) ?: return
        val preferences = applicationContext.getSharedPreferences("voice_ui", MODE_PRIVATE)
        if (preferences.getString("locale", null) == locale) return
        preferences.edit().putString("locale", locale).apply()
        runOnUiThread { AndroidVoiceService.refreshLocale() }
      }
      @JavascriptInterface fun network(): String = networkMonitor?.json ?: "{\"kind\":\"unknown\",\"metered\":true}"
      @JavascriptInterface fun landscape(active: Boolean) {
        runOnUiThread { requestedOrientation = if (active) ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE else ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED }
      }
      @JavascriptInterface fun bars(statusColor: String, navigationColor: String, lightStatus: Boolean, lightNavigation: Boolean) {
        val status = try { Color.parseColor(statusColor) } catch (_: IllegalArgumentException) { return }
        val navigation = try { Color.parseColor(navigationColor) } catch (_: IllegalArgumentException) { return }
        runOnUiThread {
          @Suppress("DEPRECATION")
          window.statusBarColor = status
          @Suppress("DEPRECATION")
          window.navigationBarColor = navigation
          WindowInsetsControllerCompat(window, view).apply {
            isAppearanceLightStatusBars = lightStatus
            isAppearanceLightNavigationBars = lightNavigation
          }
        }
      }
    }, "HubMobile")
    ViewCompat.setOnApplyWindowInsetsListener(view) { _, insets ->
      val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
      val density = resources.displayMetrics.density
      insetJson = JSONObject().apply {
        put("top", bars.top / density)
        put("bottom", if (insets.isVisible(WindowInsetsCompat.Type.ime())) 0 else bars.bottom / density)
        put("left", bars.left / density)
        put("right", bars.right / density)
        put("ime", insets.getInsets(WindowInsetsCompat.Type.ime()).bottom / density)
        val height = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) windowManager.currentWindowMetrics.bounds.height()
          else view.rootView.height
        put("screenHeight", height / density)
        put("fontScale", resources.configuration.fontScale)
      }.toString()
      updateDrawerGestureRects(view)
      view.evaluateJavascript("window.dispatchEvent(new Event('hub:insets'))", null)
      insets
    }
    ViewCompat.requestApplyInsets(view)
  }

  private fun installNativeRequests(view: WebView) {
    if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return
    WebViewCompat.addWebMessageListener(view, "HubNative", setOf("http://tauri.localhost", "https://tauri.localhost")) { _, message, origin, mainFrame, proxy ->
      if (!mainFrame || origin.host != "tauri.localhost") return@addWebMessageListener
      val text = try { message.data } catch (_: IllegalStateException) { null } ?: return@addWebMessageListener
      if (text.length > 16_384) return@addWebMessageListener
      try {
        val request = JSONObject(text)
        val id = request.getString("id").takeIf { it.length in 1..96 } ?: return@addWebMessageListener
        val method = request.getString("method")
        val args = request.optJSONObject("args") ?: JSONObject()
        val reply: (JSONObject) -> Unit = { value -> runOnUiThread {
          if (!isFinishing && !isDestroyed) {
            try { proxy.postMessage(value.put("id", id).toString()) } catch (_: IllegalStateException) { /* The sending page has gone. */ }
          }
        } }
        if (method == "takeOpenUrls") {
          val urls = JSONArray()
          while (!pendingUrls.isEmpty()) urls.put(pendingUrls.removeFirst())
          if (urlOverflow) { urls.put("yappers://invalid"); urlOverflow = false }
          reply(JSONObject().put("ok", true).put("value", urls))
        } else if (method == "notifications.takeRoutedSlot") {
          val slot = pendingRoutedSlot ?: ""
          pendingRoutedSlot = null
          reply(JSONObject().put("ok", true).put("value", JSONObject().put("slot", slot)))
        } else if (method == "updates.openStore") {
          try {
            try { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=$packageName"))) }
            catch (_: android.content.ActivityNotFoundException) { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("https://play.google.com/store/apps/details?id=$packageName"))) }
            reply(JSONObject().put("ok", true).put("value", JSONObject()))
          } catch (_: Exception) { reply(JSONObject().put("ok", false).put("error", "update_store_unavailable")) }
        } else if (method == "haptics.perform") {
          val kind = args.optString("kind")
          val effect = when (kind) {
            "longPress" -> HapticFeedbackConstants.LONG_PRESS
            "send" -> if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM else HapticFeedbackConstants.VIRTUAL_KEY
            "toggle" -> HapticFeedbackConstants.KEYBOARD_TAP
            "error" -> if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.REJECT else HapticFeedbackConstants.LONG_PRESS
            else -> -1
          }
          val now = android.os.SystemClock.uptimeMillis()
          val performed = effect >= 0 && now - lastHaptic >= 60 && view.performHapticFeedback(effect)
          if (effect >= 0) lastHaptic = now
          reply(JSONObject().put("ok", true).put("value", JSONObject().put("performed", performed)))
        } else if (updateEngine?.handle(method, args, reply) != true && fileEngine?.handle(method, args, reply) != true && notificationEngine?.handle(method, args, reply) != true && qrScope?.handle(method, args, reply) != true && microphone?.handle(method, args, reply) != true) {
          reply(JSONObject().put("ok", false).put("error", "android_native_unavailable"))
        }
      } catch (_: Exception) { /* Invalid requests never echo native exception details or supplied data. */ }
    }
  }

  private fun acceptOpenIntent(source: Intent) {
    if (source.action != Intent.ACTION_VIEW) return
    val uri = source.data ?: return
    val raw = when (uri.scheme) {
      "yappers" -> uri.toString()
      "yapjoin1" -> "yappers://spaces/join?link=" + Uri.encode(uri.toString())
      // An Android App Link arrives as the page's https URL; the web layer reads
      // its fragment and turns it into the same open intent as yappers://. The filter
      // cannot see the fragment, so a plain site link goes on to the browser (M8).
      "https" -> if (AppLinkPolicy.opensInApp(uri.toString())) uri.toString() else {
        openInBrowser(uri)
        return
      }
      else -> return
    }
    if (pendingUrls.size >= 8) urlOverflow = true
    else pendingUrls.add(if (raw.length <= 9_000) raw else "yappers://invalid")
    activeWebView?.evaluateJavascript("window.dispatchEvent(new Event('hub:open-url'))", null)
  }

  /** Hands a site link this app does not open to the browser, never back to this app. */
  private fun openInBrowser(uri: Uri) {
    if (uri.host?.lowercase() != "yapp.contact") return
    val view = Intent(Intent.ACTION_VIEW, uri).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    view.selector = Intent.makeMainSelectorActivity(Intent.ACTION_MAIN, Intent.CATEGORY_APP_BROWSER)
    try { startActivity(view) } catch (_: Exception) { /* No browser: the link opens nothing. */ }
  }

  /** The engine Rust's background notifications go through (`AndroidBackgroundPlugin`). */
  fun notifications(): AndroidNotificationEngine? = notificationEngine

  /** Tauri's own web view, which the mini app view is placed over (`WebxdcRunnerPlugin`). */
  fun mainWebView(): WebView? = activeWebView

  /** A call accepted on the lock screen, accepted here once this Activity is resumed (audio needs it). */
  private var pendingColdAnswer: String? = null
  private external fun nativeAcceptColdCall(token: String)
  private var pendingAnswer: Pair<String, Boolean>? = null
  private external fun nativeAcceptCall(callId: String, video: Boolean)
  /** A new default network or new addresses on it (`android_network.rs`). */
  private external fun nativeNetworkChanged(servers: String)

  private fun acceptNotificationIntent(source: Intent) {
    if (source.action == ColdPushNotifications.OPEN_NEWEST) {
      // M7: the activity is exported; only this app's own cold notices may open a chat.
      if (!ColdPushNotifications.acceptsTap(this, source)) return
      val slot = source.getStringExtra(ColdPushNotifications.EXTRA_SLOT)
        ?.takeIf(PushPayload::isSlot)
      // A routed notice belongs to one account and one target; only the generic hint opens
      // the newest conversation of whichever account ends up active.
      if (PushNoticePolicy.opensNewest(slot)) notificationEngine?.queueNewest()
      // The slot waits for the page; a mounted page also hears the event and takes it.
      pendingRoutedSlot = slot
      val view = activeWebView ?: return
      val event = if (slot == null) {
        "window.dispatchEvent(new Event('hub:notification-click'))"
      } else {
        // The slot is 16 lowercase hex characters, so it is safe inside the script.
        "window.dispatchEvent(new CustomEvent('hub:notification-click',{detail:{slot:'$slot'}}))"
      }
      view.evaluateJavascript(event, null)
      return
    }
    if (source.action == ColdPushNotifications.OPEN) {
      val token = source.getStringExtra(AndroidNotificationEngine.TOKEN_EXTRA) ?: ""
      if (ColdPushNotifications.beginAccept(this, token)) pendingColdAnswer = token
      return
    }
    // Accept only that call, only while it still rings, only with its app-owned receipt; checked
    // before the receipt is consumed below.
    source.getStringExtra(LockedCallActivity.ANSWER)?.let { call ->
      val token = source.getStringExtra(AndroidNotificationEngine.TOKEN_EXTRA) ?: ""
      if (source.action == AndroidNotificationEngine.TAP_ACTION &&
        AndroidNotificationEngine.ringStillValid(this, token, call)) {
        pendingAnswer = call to source.getBooleanExtra(LockedCallActivity.VIDEO, false)
      }
    }
    if (notificationEngine?.acceptIntent(source) == true) {
      activeWebView?.evaluateJavascript("window.dispatchEvent(new Event('hub:notification-click'))", null)
    }
  }

  private fun debugPreviewUrl(source: Intent): String? {
    if (!BuildConfig.DEBUG && !BuildConfig.HUB_RELEASE_BENCHMARK) return null
    val raw = source.getStringExtra("hub.mb1.preview") ?: return null
    val uri = Uri.parse(raw)
    return raw.takeIf { uri.scheme == "http" && uri.host == "10.0.2.2" && uri.port == 1426 }
  }

  /** Emulator fixtures use a plain debug WebView: Tauri's immutable IPC remains untouched. */
  private fun openDebugPreview(url: String) {
    if (!BuildConfig.DEBUG && !BuildConfig.HUB_RELEASE_BENCHMARK) return
    previewWebView?.let { previous -> (previous.parent as? android.view.ViewGroup)?.removeView(previous); previous.destroy() }
    val preview = WebView(this)
    previewWebView = preview
    preview.settings.apply {
      javaScriptEnabled = true
      domStorageEnabled = true
      allowFileAccess = false
      allowContentAccess = true
    }
    // The fixture is a plain WebView. Wry's chrome callbacks require RustWebView.
    preview.webChromeClient = WebChromeClient()
    preview.webViewClient = object : WebViewClient() {
      override fun onPageFinished(view: WebView, loadedUrl: String) {
        ViewCompat.requestApplyInsets(view)
      }
    }
    WebView.setWebContentsDebuggingEnabled(true)
    setContentView(preview)
    installWindowShim(preview)
    preview.loadUrl(url)
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    setIntent(intent)
    acceptNotificationIntent(intent)
    acceptOpenIntent(intent)
    debugPreviewUrl(intent)?.let { openDebugPreview(it) }
  }

  override fun onResume() {
    super.onResume()
    pendingAnswer?.let { (call, video) ->
      pendingAnswer = null
      try { nativeAcceptCall(call, video) }
      catch (_: Throwable) { /* The in-app card still offers Accept. */ }
    }
    pendingColdAnswer?.takeIf { getSystemService(android.app.KeyguardManager::class.java)?.isKeyguardLocked != true }?.let { token ->
      pendingColdAnswer = null
      try { nativeAcceptColdCall(token) } catch (_: UnsatisfiedLinkError) { /* Normal startup failed; receipt expires without joining. */ }
    }
    notificationEngine?.foreground()
  }

  override fun onStart() {
    super.onStart()
    // FT-08: on screen the quiet transfer service is not needed; onStop starts it again.
    AndroidTransferService.appForeground(this, true)
  }

  override fun onStop() {
    AndroidTransferService.appForeground(this, false)
    super.onStop()
  }

  override fun onConfigurationChanged(configuration: Configuration) {
    super.onConfigurationChanged(configuration)
    activeWebView?.settings?.textZoom = (configuration.fontScale * 100).toInt().coerceAtLeast(1)
    activeWebView?.let { ViewCompat.requestApplyInsets(it) }
  }

  override fun onDestroy() {
    AndroidTransferService.stop(this)
    networkMonitor?.close()
    fileEngine?.close()
    updateEngine?.close()
    notificationEngine?.close()
    qrScope?.close()
    microphone?.close()
    leftDrawerWanted=false
    rightDrawerWanted=false
    activeWebView?.let { view ->view.removeOnLayoutChangeListener(drawerLayout);if(Build.VERSION.SDK_INT>=29)view.systemGestureExclusionRects=emptyList() }
    activeWebView = null
    previewWebView?.destroy()
    previewWebView = null
    super.onDestroy()
  }
}
