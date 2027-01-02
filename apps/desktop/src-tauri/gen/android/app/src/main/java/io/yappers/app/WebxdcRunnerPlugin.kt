package io.yappers.app

import android.app.Activity
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.graphics.PixelFormat
import android.os.Binder
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Parcel
import android.os.Parcelable
import android.os.Process
import android.view.SurfaceControlViewHost
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.annotation.RequiresApi
import androidx.appcompat.app.AppCompatActivity
import androidx.webkit.WebViewFeature
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.util.concurrent.Executors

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
 * The Yapp view (note 33 section 8.3, mobile), out of the app's process. The Yapp's `WebView` lives
 * in its own service process (`YappProcessService`), drawn into a `SurfaceControlViewHost`; here the app
 * only places that surface in a `SurfaceView` over Tauri's view and answers the Yapp's requests
 * from Rust (`webxdc/runner/native_view.rs`) over `YappIpc`. A Yapp that loops, runs out of memory
 * or crashes its renderer stops only that process: the app sees the process die (or the watchdog
 * closes it), reports the renderer gone, and kills the process. Each open starts a fresh one.
 *
 * The engine configuration is unchanged from the in-process view: its own WebView profile, every
 * request answered by Rust, network loads blocked, no file or content access, no windows, no
 * downloads, every permission denied, the prelude in every frame before any app script, and the
 * bridge (`window.ipc`) only on the app's origin. The commands Rust calls are the same. Each view
 * is named by Rust's generation. Yapps need Android 11 (an out-of-process surface).
 */
@TauriPlugin
class WebxdcRunnerPlugin(private val activity: Activity) : Plugin(activity) {
  // A different process and WebView data directory per concurrent session.
  private val views = listOf(
    YappProcessService::class.java, YappProcessService2::class.java,
    YappProcessService3::class.java, YappProcessService4::class.java,
  ).map { YappSurface(activity, it) }

  @Command fun support(invoke: Invoke) = views.first().support(invoke)

  @Command fun open(invoke: Invoke) {
    activity.runOnUiThread {
      val free = views.firstOrNull { it.free() }
      if (free == null) invoke.reject("YappHostBusy") else free.open(invoke)
    }
  }

  private fun route(invoke: Invoke, id: Long, action: (YappSurface) -> Unit) {
    activity.runOnUiThread {
      val view = views.firstOrNull { it.owns(id) }
      if (view == null) invoke.reject("YappNotOpen") else action(view)
    }
  }

  @Command fun close(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcViewArgs::class.java)
    route(invoke, args.generation) { it.close(invoke, args) }
  }

  @Command fun evaluate(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcEvaluateArgs::class.java)
    route(invoke, args.generation) { it.evaluate(invoke, args) }
  }

  @Command fun setVisible(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcVisibleArgs::class.java)
    route(invoke, args.generation) { it.setVisible(invoke, args) }
  }

  @Command fun setBounds(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcBoundsArgs::class.java)
    route(invoke, args.generation) { it.setBounds(invoke, args) }
  }

  @Command fun snapshot(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcViewArgs::class.java)
    route(invoke, args.generation) { it.snapshot(invoke, args) }
  }

  override fun onPause() = views.forEach { it.onPause() }
  override fun onDestroy(activity: AppCompatActivity) = views.forEach { it.destroyHost() }
}

private class YappSurface(private val activity: Activity, private val service: Class<out YappProcessService>) {
  private var surface: SurfaceView? = null
  @Volatile private var generation = 0L
  fun owns(id: Long) = generation == id && surface != null
  fun free() = surface == null && opening == null
  private var control: IBinder? = null
  private var connection: ServiceConnection? = null
  private var yappPid = 0
  private var snapshotWaiting: Invoke? = null
  private val worker = Executors.newSingleThreadExecutor { Thread(it, "yapp-control") }

  private val main = Handler(Looper.getMainLooper())
  private var opening: Invoke? = null
  private val timeout = Runnable { failOpen("YappOpenTimeout") }

  // All lifecycle state, including the PID, belongs to the UI thread. A late
  // binder result may only finish the surface that requested it.
  private fun failOpen(reason: String) {
    val pending = opening ?: return
    destroy()
    pending.reject(reason)
  }

  private inline fun openingStep(invoke: Invoke, work: () -> Unit) {
    if (opening !== invoke) return
    runCatching(work).onFailure { failOpen(it.javaClass.simpleName) }
  }

  fun open(invoke: Invoke) {
    activity.runOnUiThread {
      if (surface != null || opening != null) {
        invoke.reject("a mini app view is already open")
        return@runOnUiThread
      }
      opening = invoke
      openingStep(invoke) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
          failOpen(YappIpc.ANDROID_OUTDATED)
          return@openingStep
        }
        val missing = missingFeatures()
        if (missing.isNotEmpty()) {
          failOpen("webview-outdated: ${missing.joinToString()}")
          return@openingStep
        }
        val args = invoke.parseArgs(WebxdcOpenArgs::class.java)
        if (!YappIpc.scriptFits(args.script)) {
          failOpen("YappScriptTooLarge")
          return@openingStep
        }
        val view = SurfaceView(activity).apply {
          setZOrderOnTop(true)
          holder.setFormat(PixelFormat.TRANSPARENT)
        }
        surface = view
        generation = args.generation
        val box = layout(args.x, args.y, args.width, args.height)
        content().addView(view, box)
        main.postDelayed(timeout, 15_000L)
        view.post { openingStep(invoke) { connect(invoke, args, view, box.width, box.height) } }
      }
    }
  }

  @RequiresApi(Build.VERSION_CODES.R)
  private fun connect(invoke: Invoke, args: WebxdcOpenArgs, view: SurfaceView, width: Int, height: Int) {
    val connected = object : ServiceConnection {
      override fun onServiceConnected(name: ComponentName, binder: IBinder) {
        openingStep(invoke) {
          if (control != null) return@openingStep
          control = binder
          binder.linkToDeath({ main.post { processGone(args.generation) } }, 0)
          val displayId = checkNotNull(view.display).displayId
          val token = checkNotNull(view.hostToken)
          worker.execute {
            val built = openRemote(invoke, binder, args, width, height, displayId, token)
            main.post { completeOpen(invoke, view, built) }
          }
        }
      }

      override fun onNullBinding(name: ComponentName) = processGone(args.generation)
      override fun onBindingDied(name: ComponentName) = processGone(args.generation)
      override fun onServiceDisconnected(name: ComponentName) = processGone(args.generation)
    }
    connection = connected
    if (!activity.bindService(Intent(activity, service), connected, Context.BIND_AUTO_CREATE)) {
      failOpen("YappBindFailed")
    }
  }

  // Tauri reflects over plugin methods even on Android 8–10. Keep API 30
  // classes out of their JVM signatures.
  @RequiresApi(Build.VERSION_CODES.R)
  private fun completeOpen(invoke: Invoke, view: SurfaceView, built: Result<SurfaceControlViewHost.SurfacePackage>) {
    if (opening !== invoke) {
      runCatching { built.getOrNull()?.release() }
      return
    }
    val pkg = built.getOrElse {
      failOpen(if (it is RemoteBuildFailure) it.reason else it.javaClass.simpleName)
      return
    }
    runCatching { view.setChildSurfacePackage(pkg) }.onFailure {
      runCatching { pkg.release() }
      failOpen(it.javaClass.simpleName)
      return
    }
    openingStep(invoke) {
      invoke.resolve(JSObject().put("nativeVisible", view.isShown).put("profile", true))
      main.removeCallbacks(timeout)
      opening = null
    }
  }

  private class RemoteBuildFailure(val reason: String) : Exception()

  @RequiresApi(Build.VERSION_CODES.R)
  private fun openRemote(
    invoke: Invoke, binder: IBinder, args: WebxdcOpenArgs, width: Int, height: Int, displayId: Int, token: IBinder,
  ): Result<SurfaceControlViewHost.SurfacePackage> = runCatching {
    val pid = call(binder, YappIpc.PID, {}, Parcel::readInt)
    check(pid > 0 && pid != Process.myPid())
    main.post { if (opening === invoke) yappPid = pid }
    call(binder, YappIpc.OPEN, { data ->
      data.writeLong(args.generation)
      data.writeString(args.url)
      data.writeString(args.script)
      data.writeInt(width)
      data.writeInt(height)
      data.writeInt(displayId)
      data.writeStrongBinder(token)
      data.writeStrongBinder(hostBinder)
    }) { reply ->
      if (reply.readInt() != 1) throw RemoteBuildFailure(reply.readString() ?: "YappBuildFailed")
      @Suppress("DEPRECATION")
      checkNotNull(reply.readParcelable<SurfaceControlViewHost.SurfacePackage>(SurfaceControlViewHost.SurfacePackage::class.java.classLoader))
    }
  }

  /** Tauri posts commands to the activity. Exceptions in a later UI callback
   * escape Tauri's command handler unless caught inside that callback. */
  private fun command(invoke: Invoke, work: () -> Unit) {
    activity.runOnUiThread {
      runCatching(work).onFailure { invoke.reject(it.javaClass.simpleName) }
    }
  }

  fun support(invoke: Invoke) = command(invoke) {
    val missing = org.json.JSONArray()
    if (!YappIpc.supported(Build.VERSION.SDK_INT)) missing.put(YappIpc.ANDROID_OUTDATED)
    else missingFeatures().forEach { missing.put(it) }
    invoke.resolve(JSObject().put("missing", missing))
  }

  fun close(invoke: Invoke, args: WebxdcViewArgs) = command(invoke) {
    val wanted = args.generation
    val binder = control
    if (surface == null || wanted != generation || binder == null) {
      invoke.resolve(JSObject().put("removed", false))
      return@command
    }
    runCatching { surface?.visibility = View.INVISIBLE }
    // A stuck transaction cannot hold the UI or the next generation open.
    var answered = false
    fun finish(removed: Boolean) {
      if (answered) return
      answered = true
      if (generation == wanted) destroy()
      invoke.resolve(JSObject().put("removed", removed))
    }
    val deadline = Runnable { finish(false) }
    main.postDelayed(deadline, YappIpc.CLOSE_WAIT_MS)
    worker.execute {
      val removed = runCatching {
        call(binder, YappIpc.CLOSE, { it.writeLong(wanted) }) { it.readInt() == 1 }
      }.getOrDefault(false)
      main.post {
        main.removeCallbacks(deadline)
        finish(removed)
      }
    }
  }

  fun evaluate(invoke: Invoke, args: WebxdcEvaluateArgs) = command(invoke) {
    val binder = currentControl(args.generation)
    worker.execute {
      val sent = if (YappIpc.scriptFits(args.script)) {
        send(binder, YappIpc.EVALUATE) {
          it.writeLong(args.generation)
          it.writeString(args.script)
        }
      } else {
        val bytes = YappIpc.pipedScript(args.script)
        if (bytes == null) {
          // The request is refused; the Yapp itself is fine.
          main.post { invoke.reject("YappScriptTooLarge") }
          return@execute
        }
        sendScript(binder, args.generation, bytes)
      }
      main.post {
        if (sent) invoke.resolve(JSObject())
        else {
          invoke.reject("YappEvaluateFailed")
          processGone(args.generation)
        }
      }
    }
  }

  private fun sendScript(binder: IBinder, generation: Long, bytes: ByteArray): Boolean {
    val pipe = runCatching { YappIpc.pipeOf(bytes) }.getOrNull() ?: return false
    // The parcel holds its own copy of the read side; this one is closed either way.
    return pipe.use { read ->
      send(binder, YappIpc.EVALUATE_PIPE) {
        it.writeLong(generation)
        it.writeParcelable(read, 0)
      }
    }
  }

  private fun currentControl(wanted: Long): IBinder =
    control.takeIf { surface != null && wanted == generation } ?: error("the mini app view is not open")

  fun setVisible(invoke: Invoke, args: WebxdcVisibleArgs) = command(invoke) {
    val current = checkNotNull(surface.takeIf { args.generation == generation })
    runCatching { current.visibility = if (args.visible) View.VISIBLE else View.INVISIBLE }.onFailure {
      processGone(args.generation)
      throw it
    }
    invoke.resolve(JSObject().put("visible", current.isShown))
  }

  fun setBounds(invoke: Invoke, args: WebxdcBoundsArgs) = command(invoke) {
    val binder = currentControl(args.generation)
    val box = layout(args.x, args.y, args.width, args.height)
    surface?.layoutParams = box
    worker.execute {
      if (!send(binder, YappIpc.RELAYOUT) { it.writeLong(args.generation); it.writeInt(box.width); it.writeInt(box.height) }) {
        main.post { processGone(args.generation) }
      }
    }
    invoke.resolve(JSObject())
  }

  fun snapshot(invoke: Invoke, args: WebxdcViewArgs) = command(invoke) {
    val binder = currentControl(args.generation)
    snapshotWaiting = invoke
    worker.execute {
      if (!send(binder, YappIpc.SNAPSHOT) { it.writeLong(args.generation) }) main.post { processGone(args.generation) }
    }
  }

  fun onPause() {
    runCatching { surface?.visibility = View.INVISIBLE }.onFailure { processGone(generation) }
  }

  fun destroyHost() {
    if (opening != null) failOpen("YappActivityDestroyed") else destroy()
    worker.shutdown()
  }

  private fun processGone(wanted: Long) {
    if (wanted != generation || surface == null) return
    if (opening != null) {
      failOpen("YappServiceDisconnected")
    } else {
      destroy()
      runCatching { WebxdcNative.nativeEvent(wanted, WebxdcNative.EVENT_RENDERER_GONE, "") }
    }
  }

  private fun destroy() {
    main.removeCallbacks(timeout)
    opening = null
    val current = surface
    val binder = control
    val pid = yappPid
    surface = null
    generation = 0L
    control = null
    yappPid = 0
    runCatching { (current?.parent as? ViewGroup)?.removeView(current) }
    connection?.let { runCatching { activity.unbindService(it) } }
    connection = null
    runCatching { if (pid > 0 && pid != Process.myPid() && binder?.isBinderAlive == true) Process.killProcess(pid) }
    snapshotWaiting?.reject("YappServiceDisconnected")
    snapshotWaiting = null
  }

  private fun missingFeatures(): List<String> = REQUIRED_FEATURES.filterNot(WebViewFeature::isFeatureSupported)

  // -- The host side of `YappIpc`: the Yapp process asks, Rust answers. --

  private val hostBinder = object : Binder() {
    override fun onTransact(code: Int, data: Parcel, reply: Parcel?, flags: Int): Boolean {
      if (!YappIpc.fromThisApp()) return false
      if (code !in YappIpc.SERVE..YappIpc.SNAPSHOT_RESULT) return super.onTransact(code, data, reply, flags)
      data.enforceInterface(YappIpc.HOST)
      val wanted = data.readLong()
      if (wanted != generation) return false
      return try {
        handle(code, data, reply, wanted)
        true
      } catch (_: Exception) {
        main.post { processGone(wanted) }
        false
      } catch (_: LinkageError) {
        main.post { processGone(wanted) }
        false
      }
    }

    private fun handle(code: Int, data: Parcel, reply: Parcel?, wanted: Long) {
      when (code) {
        YappIpc.SERVE -> {
          val method = data.readString().orEmpty()
          val url = data.readString().orEmpty()
          val framed = WebxdcNative.nativeServe(wanted, method, url)
          reply?.writeNoException()
          if (framed == null) {
            reply?.writeInt(0)
          } else {
            reply?.writeInt(1)
            reply?.writeParcelable(YappIpc.pipeOf(framed), Parcelable.PARCELABLE_WRITE_RETURN_VALUE)
          }
        }
        YappIpc.MESSAGE -> {
          val origin = data.readString().orEmpty()
          val body = data.createByteArray()
          // Parsed and judged by Rust on this binder thread, never on the app's UI thread.
          if (body != null && body.size <= YappIpc.MAX_MESSAGE_BYTES) {
            WebxdcNative.nativeMessage(wanted, origin, String(body, Charsets.UTF_8))
          }
          reply?.writeNoException()
        }
        YappIpc.NAVIGABLE -> {
          val allowed = WebxdcNative.nativeNavigable(wanted, data.readString().orEmpty())
          reply?.writeNoException()
          reply?.writeInt(if (allowed) 1 else 0)
        }
        YappIpc.EVENT -> {
          val event = data.readInt()
          WebxdcNative.nativeEvent(wanted, event, data.readString().orEmpty())
        }
        YappIpc.SNAPSHOT_RESULT -> {
          val value = data.readString() ?: "null"
          activity.runOnUiThread {
            if (generation != wanted) return@runOnUiThread
            snapshotWaiting?.resolve(JSObject().put("value", value))
            snapshotWaiting = null
          }
        }
      }
    }
  }

  private fun <T> call(binder: IBinder, code: Int, write: (Parcel) -> Unit, read: (Parcel) -> T): T {
    val data = Parcel.obtain()
    val reply = Parcel.obtain()
    return try {
      data.writeInterfaceToken(YappIpc.CONTROL)
      write(data)
      check(binder.transact(code, data, reply, 0))
      reply.readException()
      read(reply)
    } finally {
      reply.recycle()
      data.recycle()
    }
  }

  private fun send(binder: IBinder, code: Int, write: (Parcel) -> Unit): Boolean {
    val data = Parcel.obtain()
    return try {
      data.writeInterfaceToken(YappIpc.CONTROL)
      write(data)
      binder.transact(code, data, null, IBinder.FLAG_ONEWAY)
    } catch (_: Exception) {
      false
    } finally {
      data.recycle()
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
