package io.yappers.app

import android.annotation.SuppressLint
import android.app.Service
import android.content.Intent
import android.graphics.Bitmap
import android.hardware.display.DisplayManager
import android.net.Uri
import android.os.Binder
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Parcel
import android.os.ParcelFileDescriptor
import android.os.Process
import android.view.SurfaceControlViewHost
import android.view.View
import android.view.WindowManager
import android.webkit.GeolocationPermissions
import android.webkit.JsPromptResult
import android.webkit.JsResult
import android.webkit.PermissionRequest
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.annotation.RequiresApi
import androidx.webkit.JavaScriptReplyProxy
import androidx.webkit.ProfileStore
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import java.io.ByteArrayInputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * The Yapp process (`android:process=":yapp"`, see the manifest): one Yapp's WebView, drawn into a
 * `SurfaceControlViewHost` whose surface the app shows over its own view. Nothing of Tauri or Rust
 * is loaded here; every request, bridge message, navigation and event goes to the app over
 * `YappIpc`, and the app answers from Rust exactly as it did for the in-process view.
 *
 * The WebView of this process has its own data directory and its own renderer, so a Yapp that loops
 * or crashes stops only this process. The app kills it after every close and whenever the host's
 * watchdog gives up on it; each open starts a fresh process.
 */
open class YappProcessService : Service() {
  private val main = Handler(Looper.getMainLooper())
  private var host: SurfaceControlViewHost? = null
  private var view: WebView? = null
  private var generation = 0L
  private var profile: String? = null
  @Volatile private var callback: IBinder? = null

  override fun onBind(intent: Intent): IBinder = control

  override fun onDestroy() {
    tearDown()
    super.onDestroy()
  }

  private val control = object : Binder() {
    override fun onTransact(code: Int, data: Parcel, reply: Parcel?, flags: Int): Boolean {
      if (!YappIpc.fromThisApp()) return false
      if (code !in YappIpc.OPEN..YappIpc.EVALUATE_PIPE) return super.onTransact(code, data, reply, flags)
      data.enforceInterface(YappIpc.CONTROL)
      when (code) {
        YappIpc.OPEN -> open(data, reply)
        YappIpc.EVALUATE -> {
          val wanted = data.readLong()
          val script = data.readString().orEmpty()
          main.post { if (wanted == generation) view?.evaluateJavascript(script, null) }
        }
        YappIpc.EVALUATE_PIPE -> {
          val wanted = data.readLong()
          // Read here, on the binder thread: one-way calls run one after another, so the scripts
          // keep their order, and this process's main thread never waits for the app's.
          @Suppress("DEPRECATION")
          val pipe = data.readParcelable<ParcelFileDescriptor>(ParcelFileDescriptor::class.java.classLoader)
          val script = runCatching {
            pipe?.let { ParcelFileDescriptor.AutoCloseInputStream(it) }
              ?.use { YappIpc.readBounded(it, YappIpc.MAX_SCRIPT_BYTES) }
          }.getOrNull()
          if (script != null) {
            val text = String(script, Charsets.UTF_8)
            main.post { if (wanted == generation) view?.evaluateJavascript(text, null) }
          }
        }
        YappIpc.RELAYOUT -> {
          val wanted = data.readLong()
          val width = data.readInt()
          val height = data.readInt()
          main.post {
            if (wanted == generation && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) host?.relayout(width, height)
          }
        }
        YappIpc.CLOSE -> {
          val wanted = data.readLong()
          val removed = onMain { if (wanted == generation) tearDown() else false } ?: false
          reply?.writeNoException()
          reply?.writeInt(if (removed) 1 else 0)
        }
        YappIpc.SNAPSHOT -> {
          val wanted = data.readLong()
          main.post {
            val current = view?.takeIf { wanted == generation } ?: return@post
            current.evaluateJavascript("JSON.stringify(window.__WEBXDC_PROBE__ ?? null)") { value ->
              host(YappIpc.SNAPSHOT_RESULT, oneway = true) { it.writeLong(wanted); it.writeString(value ?: "null") }
            }
          }
        }
        YappIpc.PID -> {
          reply?.writeNoException()
          reply?.writeInt(Process.myPid())
        }
      }
      return true
    }
  }

  private fun open(data: Parcel, reply: Parcel?) {
    val wanted = data.readLong()
    val url = data.readString().orEmpty()
    val script = data.readString().orEmpty()
    val width = data.readInt()
    val height = data.readInt()
    val displayId = data.readInt()
    val hostToken = data.readStrongBinder()
    val hostCallback = data.readStrongBinder()
    val built: Result<SurfaceControlViewHost.SurfacePackage> = onMain {
      if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
        Result.failure(IllegalStateException(YappIpc.ANDROID_OUTDATED))
      } else {
        runCatching { build(wanted, url, script, width, height, displayId, hostToken, hostCallback) }
      }
    } ?: Result.failure(IllegalStateException("the Yapp process did not answer"))
    reply?.writeNoException()
    built.fold(
      onSuccess = { surface ->
        reply?.writeInt(1)
        try {
          reply?.writeParcelable(surface, 0)
        } finally {
          surface.release()
        }
      },
      onFailure = { error ->
        onMain { tearDown() }
        reply?.writeInt(0)
        reply?.writeString(error.javaClass.simpleName)
      },
    )
  }

  // The file-URL and database switches are deprecated defaults; set anyway, so no engine default decides.
  @Suppress("DEPRECATION")
  @SuppressLint("SetJavaScriptEnabled")
  @RequiresApi(30)
  private fun build(
    wanted: Long, url: String, script: String, width: Int, height: Int, displayId: Int,
    hostToken: IBinder?, hostCallback: IBinder?,
  ): SurfaceControlViewHost.SurfacePackage {
    check(view == null) { "a Yapp view is already open" }
    check((application as YappersApplication).yappDirectoryReady)
    val display = getSystemService(DisplayManager::class.java).getDisplay(displayId)
      ?: error("the display is gone")
    val context = createDisplayContext(display).createWindowContext(WindowManager.LayoutParams.TYPE_APPLICATION, null)
    generation = wanted
    callback = hostCallback
    // Profiles left by a killed run go first; this run gets a fresh one.
    runCatching {
      val store = ProfileStore.getInstance()
      store.allProfileNames.filter { it.startsWith("webxdc-") }.forEach { runCatching { store.deleteProfile(it) } }
    }
    val webView = WebView(context)
    view = webView
    val name = "webxdc-$wanted"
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
    WebViewCompat.addDocumentStartJavaScript(webView, script, setOf("*"))
    WebViewCompat.addWebMessageListener(webView, "ipc", setOf(ORIGIN), object : WebViewCompat.WebMessageListener {
      override fun onPostMessage(source: WebView, message: WebMessageCompat, sourceOrigin: Uri, isMainFrame: Boolean, replyProxy: JavaScriptReplyProxy) {
        val body = try { message.data } catch (_: IllegalStateException) { null } ?: return
        if (source !== view || body.length > YappIpc.MAX_MESSAGE_BYTES) return
        val bytes = body.toByteArray(Charsets.UTF_8)
        // Rust drops a message over its bound anyway; never send one the binder cannot carry.
        if (bytes.size > YappIpc.MAX_MESSAGE_BYTES) return
        val origin = sourceOrigin.toString()
        host(YappIpc.MESSAGE, oneway = false) { it.writeLong(wanted); it.writeString(origin); it.writeByteArray(bytes) }
      }
    })
    webView.webViewClient = object : WebViewClient() {
      override fun shouldInterceptRequest(source: WebView, request: WebResourceRequest): WebResourceResponse {
        val response = serve(wanted, request.method, request.url.toString()) ?: WebxdcResponse.REFUSED
        return WebResourceResponse(response.mimeType, response.encoding, response.status, response.reason,
          response.headers, ByteArrayInputStream(response.body))
      }

      override fun shouldOverrideUrlLoading(source: WebView, request: WebResourceRequest): Boolean =
        !navigable(wanted, request.url.toString())

      override fun onPageStarted(source: WebView, url: String, favicon: Bitmap?) =
        event(wanted, WebxdcNative.EVENT_PAGE_STARTED, url)

      override fun onPageFinished(source: WebView, url: String) =
        event(wanted, WebxdcNative.EVENT_PAGE_FINISHED, url)

      // The renderer this Yapp crashed (or the system took) ends only this process's view; the app
      // closes it and offers Reload.
      override fun onRenderProcessGone(source: WebView, detail: RenderProcessGoneDetail): Boolean {
        event(wanted, WebxdcNative.EVENT_RENDERER_GONE, "")
        if (source === view) tearDown() else source.destroy()
        return true
      }
    }
    webView.webChromeClient = object : WebChromeClient() {
      override fun onCreateWindow(source: WebView, isDialog: Boolean, isUserGesture: Boolean, resultMsg: Message?): Boolean {
        event(wanted, WebxdcNative.EVENT_NEW_WINDOW, source.hitTestResult.extra ?: "window.open")
        return false
      }

      override fun onPermissionRequest(request: PermissionRequest) = request.deny()

      override fun onGeolocationPermissionsShowPrompt(origin: String?, callback: GeolocationPermissions.Callback) =
        callback.invoke(origin, false, false)

      override fun onShowCustomView(custom: View?, callback: WebChromeClient.CustomViewCallback) = callback.onCustomViewHidden()

      // No dialog windows from an embedded surface (and none a Yapp could use to imitate the host).
      override fun onJsAlert(view: WebView?, url: String?, message: String?, result: JsResult): Boolean { result.cancel(); return true }
      override fun onJsConfirm(view: WebView?, url: String?, message: String?, result: JsResult): Boolean { result.cancel(); return true }
      override fun onJsPrompt(view: WebView?, url: String?, message: String?, defaultValue: String?, result: JsPromptResult): Boolean { result.cancel(); return true }
    }
    webView.setDownloadListener { target, _, _, _, _ -> event(wanted, WebxdcNative.EVENT_DOWNLOAD, target) }
    val surfaceHost = SurfaceControlViewHost(context, display, hostToken)
    host = surfaceHost
    surfaceHost.setView(webView, width.coerceAtLeast(1), height.coerceAtLeast(1))
    webView.loadUrl(url)
    return surfaceHost.surfacePackage ?: error("the Yapp surface is unavailable")
  }

  /** Take the view down and delete its profile; answers whether the profile is gone. */
  private fun tearDown(): Boolean {
    val current = view ?: return false
    view = null
    callback = null
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) runCatching { host?.release() }
    host = null
    runCatching { current.stopLoading() }
    runCatching { current.destroy() }
    val name = profile ?: return false
    profile = null
    return runCatching { ProfileStore.getInstance().deleteProfile(name) }.getOrDefault(false)
  }

  // -- Calls to the app (then Rust) --

  private fun serve(wanted: Long, method: String, url: String): WebxdcResponse? {
    val reply = Parcel.obtain()
    val data = Parcel.obtain()
    return try {
      val target = callback ?: return null
      data.writeInterfaceToken(YappIpc.HOST)
      data.writeLong(wanted)
      data.writeString(method)
      data.writeString(url)
      if (!target.transact(YappIpc.SERVE, data, reply, 0)) return null
      reply.readException()
      if (reply.readInt() == 0) return null
      @Suppress("DEPRECATION")
      val pipe = reply.readParcelable<ParcelFileDescriptor>(ParcelFileDescriptor::class.java.classLoader) ?: return null
      val framed = ParcelFileDescriptor.AutoCloseInputStream(pipe).use { YappIpc.readBounded(it, YappIpc.MAX_SERVED_BYTES) }
      framed?.let(WebxdcResponse::decode)
    } catch (_: Exception) {
      null
    } finally {
      data.recycle()
      reply.recycle()
    }
  }

  private fun navigable(wanted: Long, url: String): Boolean {
    var allowed = false
    host(YappIpc.NAVIGABLE, oneway = false, read = { allowed = it.readInt() == 1 }) {
      it.writeLong(wanted); it.writeString(url)
    }
    return allowed
  }

  private fun event(wanted: Long, code: Int, url: String) =
    host(YappIpc.EVENT, oneway = true) { it.writeLong(wanted); it.writeInt(code); it.writeString(url) }

  /** One call to the app; a gone app (or a failed call) is simply no answer. */
  private fun host(code: Int, oneway: Boolean, read: (Parcel) -> Unit = {}, write: (Parcel) -> Unit) {
    val target = callback ?: return
    val data = Parcel.obtain()
    val reply = if (oneway) null else Parcel.obtain()
    try {
      data.writeInterfaceToken(YappIpc.HOST)
      write(data)
      if (target.transact(code, data, reply, if (oneway) IBinder.FLAG_ONEWAY else 0) && reply != null) {
        reply.readException()
        read(reply)
      }
    } catch (_: Exception) {
    } finally {
      data.recycle()
      reply?.recycle()
    }
  }

  /** Run `work` on this process's main thread and wait for it (never the app's thread). */
  private fun <T> onMain(work: () -> T): T? {
    if (Looper.myLooper() == Looper.getMainLooper()) return work()
    var result: T? = null
    val done = CountDownLatch(1)
    main.post { try { result = work() } finally { done.countDown() } }
    return if (done.await(10, TimeUnit.SECONDS)) result else null
  }

  private companion object {
    const val ORIGIN = "http://xdc.localhost"
  }
}

class YappProcessService2 : YappProcessService()
class YappProcessService3 : YappProcessService()
class YappProcessService4 : YappProcessService()
