package io.yappers.app

import android.annotation.SuppressLint
import android.app.Activity
import android.graphics.Bitmap
import android.net.Uri
import android.os.Message
import android.view.View
import android.view.ViewGroup
import android.webkit.GeolocationPermissions
import android.webkit.PermissionRequest
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import androidx.appcompat.app.AppCompatActivity
import androidx.webkit.JavaScriptReplyProxy
import androidx.webkit.ProfileStore
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.ByteArrayInputStream

@InvokeArg
internal class WebxdcOpenArgs {
  var generation: Long = 0
  var url: String = ""
  var script: String = ""
  var x: Double = 0.0
  var y: Double = 0.0
  var width: Double = 1.0
  var height: Double = 1.0
}

@InvokeArg
internal class WebxdcViewArgs {
  var generation: Long = 0
}

@InvokeArg
internal class WebxdcEvaluateArgs {
  var generation: Long = 0
  var script: String = ""
}

@InvokeArg
internal class WebxdcVisibleArgs {
  var generation: Long = 0
  var visible: Boolean = false
}

@InvokeArg
internal class WebxdcBoundsArgs {
  var generation: Long = 0
  var x: Double = 0.0
  var y: Double = 0.0
  var width: Double = 1.0
  var height: Double = 1.0
}

/**
 * The mini app view (note 33 section 8.3, mobile): a plain `WebView` placed over Tauri's own, with
 * nothing of Tauri in it. It runs in its own WebView profile (a WebView without profiles refuses the
 * view: the card asks for a Google Play update of Android System WebView), answers every request itself (the
 * app's files from Rust, an empty refusal for anything else), blocks network loads, has no file or
 * content access, opens no window, downloads nothing and denies every permission. The prelude runs
 * in every frame of the app's origin before any app script, and the bridge (`window.ipc`) exists
 * only there. Rust decides everything (`webxdc/runner/native_view.rs`); this class only carries the
 * engine configuration. One view at a time, named by Rust's generation.
 */
@TauriPlugin
class WebxdcRunnerPlugin(private val activity: Activity) : Plugin(activity) {
  private var view: WebView? = null
  private var generation = 0L
  private var profile: String? = null

  @Command fun open(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcOpenArgs::class.java)
    activity.runOnUiThread {
      try {
        if (view != null) { invoke.reject("a mini app view is already open"); return@runOnUiThread }
        val missing = missingFeatures()
        if (missing.isNotEmpty()) { invoke.reject("webview-outdated: this WebView lacks ${missing.joinToString()}"); return@runOnUiThread }
        val built = build(args)
        invoke.resolve(JSObject().put("nativeVisible", built.isShown).put("profile", true))
      } catch (error: Exception) {
        destroy()
        invoke.reject("the mini app view could not be built: ${error.message}")
      }
    }
  }

  /** The required WebView features this device lacks (Rust asks at startup, off the UI thread). */
  @Command fun support(invoke: Invoke) {
    val missing = org.json.JSONArray()
    missingFeatures().forEach { missing.put(it) }
    invoke.resolve(JSObject().put("missing", missing))
  }

  @Command fun close(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcViewArgs::class.java)
    activity.runOnUiThread {
      if (view == null || args.generation != generation) {
        invoke.resolve(JSObject().put("removed", false))
        return@runOnUiThread
      }
      invoke.resolve(JSObject().put("removed", destroy()))
    }
  }

  @Command fun evaluate(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcEvaluateArgs::class.java)
    activity.runOnUiThread {
      val current = current(args.generation) ?: run { invoke.reject("the mini app view is not open"); return@runOnUiThread }
      current.evaluateJavascript(args.script, null)
      invoke.resolve(JSObject())
    }
  }

  @Command fun setVisible(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcVisibleArgs::class.java)
    activity.runOnUiThread {
      val current = current(args.generation) ?: run { invoke.reject("the mini app view is not open"); return@runOnUiThread }
      current.visibility = if (args.visible) View.VISIBLE else View.INVISIBLE
      invoke.resolve(JSObject().put("visible", current.isShown))
    }
  }

  @Command fun setBounds(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcBoundsArgs::class.java)
    activity.runOnUiThread {
      val current = current(args.generation) ?: run { invoke.reject("the mini app view is not open"); return@runOnUiThread }
      current.layoutParams = layout(args.x, args.y, args.width, args.height)
      invoke.resolve(JSObject())
    }
  }

  /** The hostile probe's live state (runtime-e2e harness only; Rust never calls it otherwise). */
  @Command fun snapshot(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcViewArgs::class.java)
    activity.runOnUiThread {
      val current = current(args.generation) ?: run { invoke.reject("the mini app view is not open"); return@runOnUiThread }
      current.evaluateJavascript("JSON.stringify(window.__WEBXDC_PROBE__ ?? null)") { value ->
        invoke.resolve(JSObject().put("value", value ?: "null"))
      }
    }
  }

  /** Backgrounding hides the view at once; the host closes it as well. */
  override fun onPause() {
    view?.let { current ->
      current.visibility = View.INVISIBLE
      current.onPause()
    }
  }

  override fun onResume() {
    view?.onResume()
  }

  override fun onDestroy(activity: AppCompatActivity) {
    destroy()
  }

  private fun missingFeatures(): List<String> = REQUIRED_FEATURES.filterNot(WebViewFeature::isFeatureSupported)

  private fun current(expected: Long): WebView? = view?.takeIf { generation == expected }

  // The file-URL and database switches are deprecated defaults; set anyway, so no engine default decides.
  @Suppress("DEPRECATION")
  @SuppressLint("SetJavaScriptEnabled")
  private fun build(args: WebxdcOpenArgs): WebView {
    val webView = WebView(activity)
    view = webView
    generation = args.generation
    // Its own profile: no cookie, storage or cache shared with Tauri's view. It must be set before
    // the view is used for anything else.
    val name = "webxdc-${args.generation}"
    ProfileStore.getInstance().getOrCreateProfile(name)
    WebViewCompat.setProfile(webView, name)
    profile = name
    webView.settings.apply {
      javaScriptEnabled = true
      javaScriptCanOpenWindowsAutomatically = false
      setSupportMultipleWindows(true)
      allowFileAccess = false
      allowContentAccess = false
      allowFileAccessFromFileURLs = false
      allowUniversalAccessFromFileURLs = false
      blockNetworkLoads = true
      domStorageEnabled = false
      databaseEnabled = false
      setGeolocationEnabled(false)
      mediaPlaybackRequiresUserGesture = true
      cacheMode = WebSettings.LOAD_NO_CACHE
      safeBrowsingEnabled = false
      mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
    }
    android.webkit.CookieManager.getInstance().setAcceptThirdPartyCookies(webView, false)
    // Every frame: a src-less or about:blank iframe of the app has no origin the app's rule would
    // match, and only the app's own files ever load in this view (the engine self-test checks both).
    WebViewCompat.addDocumentStartJavaScript(webView, args.script, setOf("*"))
    WebViewCompat.addWebMessageListener(webView, "ipc", setOf(ORIGIN), object : WebViewCompat.WebMessageListener {
      override fun onPostMessage(source: WebView, message: WebMessageCompat, sourceOrigin: Uri, isMainFrame: Boolean, replyProxy: JavaScriptReplyProxy) {
        val body = message.data ?: return
        if (source === view) WebxdcNative.nativeMessage(generation, sourceOrigin.toString(), body)
      }
    })
    val built = args.generation
    webView.webViewClient = object : WebViewClient() {
      override fun shouldInterceptRequest(source: WebView, request: WebResourceRequest): WebResourceResponse {
        val framed = WebxdcNative.nativeServe(built, request.method, request.url.toString())
        val response = framed?.let(WebxdcResponse::decode) ?: WebxdcResponse.REFUSED
        return WebResourceResponse(response.mimeType, response.encoding, response.status, response.reason,
          response.headers, ByteArrayInputStream(response.body))
      }

      override fun shouldOverrideUrlLoading(source: WebView, request: WebResourceRequest): Boolean =
        !WebxdcNative.nativeNavigable(built, request.url.toString())

      override fun onPageStarted(source: WebView, url: String, favicon: Bitmap?) =
        WebxdcNative.nativeEvent(built, WebxdcNative.EVENT_PAGE_STARTED, url)

      override fun onPageFinished(source: WebView, url: String) =
        WebxdcNative.nativeEvent(built, WebxdcNative.EVENT_PAGE_FINISHED, url)

      // A renderer the app crashed or that the system took takes only this view down.
      override fun onRenderProcessGone(source: WebView, detail: RenderProcessGoneDetail): Boolean {
        WebxdcNative.nativeEvent(built, WebxdcNative.EVENT_RENDERER_GONE, source.url ?: "")
        if (source === view) destroy() else source.destroy()
        return true
      }
    }
    webView.webChromeClient = object : WebChromeClient() {
      override fun onCreateWindow(source: WebView, isDialog: Boolean, isUserGesture: Boolean, resultMsg: Message?): Boolean {
        val target = source.hitTestResult.extra ?: "window.open"
        WebxdcNative.nativeEvent(built, WebxdcNative.EVENT_NEW_WINDOW, target)
        return false
      }

      override fun onPermissionRequest(request: PermissionRequest) = request.deny()

      override fun onGeolocationPermissionsShowPrompt(origin: String?, callback: GeolocationPermissions.Callback) =
        callback.invoke(origin, false, false)

      override fun onShowCustomView(custom: View?, callback: WebChromeClient.CustomViewCallback) = callback.onCustomViewHidden()
    }
    webView.setDownloadListener { url, _, _, _, _ -> WebxdcNative.nativeEvent(built, WebxdcNative.EVENT_DOWNLOAD, url) }
    content().addView(webView, layout(args.x, args.y, args.width, args.height))
    webView.loadUrl(args.url)
    return webView
  }

  /** Take the view down and delete its profile; answers whether the profile (or origin data) is gone. */
  private fun destroy(): Boolean {
    val current = view ?: return false
    view = null
    (current.parent as? ViewGroup)?.removeView(current)
    current.stopLoading()
    current.destroy()
    val name = profile ?: return false
    profile = null
    return try {
      ProfileStore.getInstance().deleteProfile(name)
    } catch (_: IllegalStateException) {
      // Still in use for a moment after destroy: delete it on the next turn of the UI thread.
      current.post { runCatching { ProfileStore.getInstance().deleteProfile(name) } }
      false
    }
  }

  private fun content(): FrameLayout = activity.findViewById(android.R.id.content)

  /** CSS pixels of Tauri's view, placed over that view inside the content frame. */
  private fun layout(x: Double, y: Double, width: Double, height: Double): FrameLayout.LayoutParams {
    val density = activity.resources.displayMetrics.density
    val main = (activity as? MainActivity)?.mainWebView()
    val offset = IntArray(2)
    val frame = IntArray(2)
    main?.getLocationInWindow(offset)
    content().getLocationInWindow(frame)
    val box = WebxdcBox.of(x, y, width, height, density, offset[0] - frame[0], offset[1] - frame[1])
    return FrameLayout.LayoutParams(box.width, box.height).apply {
      leftMargin = box.left
      topMargin = box.top
    }
  }

  private companion object {
    const val ORIGIN = "http://xdc.localhost"
    /**
     * Without these the view would share Tauri's profile, the prelude could not reach every frame
     * before app code, or the bridge would have no origin check.
     */
    val REQUIRED_FEATURES = listOf(
      WebViewFeature.MULTI_PROFILE,
      WebViewFeature.DOCUMENT_START_SCRIPT,
      WebViewFeature.WEB_MESSAGE_LISTENER,
    )
  }
}

/** A CSS-pixel box of Tauri's view in device pixels of the content frame. Pure, tested on the JVM. */
internal data class WebxdcBox(val left: Int, val top: Int, val width: Int, val height: Int) {
  companion object {
    fun of(x: Double, y: Double, width: Double, height: Double, density: Float, originX: Int, originY: Int) = WebxdcBox(
      originX + Math.round(x * density).toInt(),
      originY + Math.round(y * density).toInt(),
      Math.round(width * density).toInt().coerceAtLeast(1),
      Math.round(height * density).toInt().coerceAtLeast(1),
    )
  }
}
