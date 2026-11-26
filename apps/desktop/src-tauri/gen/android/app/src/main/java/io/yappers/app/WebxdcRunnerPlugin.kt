package io.yappers.app

import android.app.Activity
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.graphics.PixelFormat
import android.os.Binder
import android.os.Build
import android.os.IBinder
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
import java.util.concurrent.TimeUnit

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
 * in the `:yapp` process (`YappProcessService`), drawn into a `SurfaceControlViewHost`; here the app
 * only places that surface in a `SurfaceView` over Tauri's view and answers the Yapp's requests
 * from Rust (`webxdc/runner/native_view.rs`) over `YappIpc`. A Yapp that loops, runs out of memory
 * or crashes its renderer stops only that process: the app sees the process die (or the watchdog
 * closes it), reports the renderer gone, and kills the process. Each open starts a fresh one.
 *
 * The engine configuration is unchanged from the in-process view: its own WebView profile, every
 * request answered by Rust, network loads blocked, no file or content access, no windows, no
 * downloads, every permission denied, the prelude in every frame before any app script, and the
 * bridge (`window.ipc`) only on the app's origin. The commands Rust calls are the same. One view at
 * a time, named by Rust's generation. Yapps need Android 11 (an out-of-process surface).
 */
@TauriPlugin
class WebxdcRunnerPlugin(private val activity: Activity) : Plugin(activity) {
  private var surface: SurfaceView? = null
  private var generation = 0L
  private var control: IBinder? = null
  private var connection: ServiceConnection? = null
  private var yappPid = 0
  private var snapshotWaiting: Invoke? = null
  private val worker = Executors.newSingleThreadExecutor { Thread(it, "yapp-control") }

  @Command fun open(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcOpenArgs::class.java)
    activity.runOnUiThread {
      if (surface != null) { invoke.reject("a mini app view is already open"); return@runOnUiThread }
      if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
        invoke.reject("${YappIpc.ANDROID_OUTDATED}: Yapps need Android 11 or newer")
        return@runOnUiThread
      }
      val missing = missingFeatures()
      if (missing.isNotEmpty()) { invoke.reject("webview-outdated: this WebView lacks ${missing.joinToString()}"); return@runOnUiThread }
      val view = SurfaceView(activity).apply {
        setZOrderOnTop(true)
        holder.setFormat(PixelFormat.TRANSPARENT)
      }
      surface = view
      generation = args.generation
      val box = layout(args.x, args.y, args.width, args.height)
      content().addView(view, box)
      // The host token exists once the surface view is attached.
      view.post { connect(invoke, args, view, box.width, box.height) }
    }
  }

  @RequiresApi(Build.VERSION_CODES.R)
  private fun connect(invoke: Invoke, args: WebxdcOpenArgs, view: SurfaceView, width: Int, height: Int) {
    if (surface !== view) { invoke.reject("the mini app view was closed"); return }
    val connected = object : ServiceConnection {
      override fun onServiceConnected(name: ComponentName, binder: IBinder) {
        if (surface !== view) return
        control = binder
        // The Yapp process died (a crash, the system, the watchdog's kill): its renderer is gone.
        runCatching { binder.linkToDeath({ processGone(args.generation) }, 0) }
        val displayId = activity.display?.displayId ?: 0
        val token = view.hostToken
        worker.execute {
          val built = openRemote(binder, args, width, height, displayId, token)
          activity.runOnUiThread {
            if (surface !== view) { invoke.reject("the mini app view was closed"); return@runOnUiThread }
            built.fold(
              onSuccess = { pkg ->
                view.setChildSurfacePackage(pkg)
                invoke.resolve(JSObject().put("nativeVisible", view.isShown).put("profile", true))
              },
              onFailure = { error ->
                destroy()
                invoke.reject("the mini app view could not be built: ${error.message}")
              },
            )
          }
        }
      }

      override fun onServiceDisconnected(name: ComponentName) {
        activity.runOnUiThread { processGone(args.generation) }
      }
    }
    connection = connected
    val bound = activity.bindService(Intent(activity, YappProcessService::class.java), connected, Context.BIND_AUTO_CREATE)
    if (!bound) {
      destroy()
      invoke.reject("the mini app view could not be built: the Yapp process did not start")
    }
  }

  @RequiresApi(Build.VERSION_CODES.R)
  private fun openRemote(
    binder: IBinder, args: WebxdcOpenArgs, width: Int, height: Int, displayId: Int, token: IBinder?,
  ): Result<SurfaceControlViewHost.SurfacePackage> = runCatching {
    yappPid = call(binder, YappIpc.PID) { }?.readInt() ?: 0
    val reply = call(binder, YappIpc.OPEN) {
      it.writeLong(args.generation)
      it.writeString(args.url)
      it.writeString(args.script)
      it.writeInt(width)
      it.writeInt(height)
      it.writeInt(displayId)
      it.writeStrongBinder(token)
      it.writeStrongBinder(hostBinder)
    } ?: error("the Yapp process did not answer")
    if (reply.readInt() != 1) error(reply.readString() ?: "the Yapp view could not be built")
    @Suppress("DEPRECATION")
    reply.readParcelable<SurfaceControlViewHost.SurfacePackage>(SurfaceControlViewHost.SurfacePackage::class.java.classLoader)
      ?: error("the Yapp surface is missing")
  }

  /** The required WebView features (and Android version) this device lacks. */
  @Command fun support(invoke: Invoke) {
    val missing = org.json.JSONArray()
    if (!YappIpc.supported(Build.VERSION.SDK_INT)) missing.put(YappIpc.ANDROID_OUTDATED)
    missingFeatures().forEach { missing.put(it) }
    invoke.resolve(JSObject().put("missing", missing))
  }

  @Command fun close(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcViewArgs::class.java)
    activity.runOnUiThread {
      if (surface == null || args.generation != generation) {
        invoke.resolve(JSObject().put("removed", false))
        return@runOnUiThread
      }
      val binder = control
      surface?.visibility = View.INVISIBLE
      // The Yapp process answers whether its profile is gone, within a bound; then the surface goes,
      // the connection is let go and the process is killed, whatever it answered.
      worker.execute {
        val removed = binder?.let { closeRemote(it, args.generation) } ?: false
        activity.runOnUiThread {
          destroy()
          killYapp()
          invoke.resolve(JSObject().put("removed", removed))
        }
      }
    }
  }

  private fun closeRemote(binder: IBinder, wanted: Long): Boolean {
    val answer = Executors.newSingleThreadExecutor().submit<Boolean> {
      call(binder, YappIpc.CLOSE) { it.writeLong(wanted) }?.readInt() == 1
    }
    return runCatching { answer.get(YappIpc.CLOSE_WAIT_MS, TimeUnit.MILLISECONDS) }.getOrDefault(false)
  }

  @Command fun evaluate(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcEvaluateArgs::class.java)
    activity.runOnUiThread {
      val binder = control.takeIf { surface != null && args.generation == generation }
        ?: run { invoke.reject("the mini app view is not open"); return@runOnUiThread }
      // One way: a Yapp process that is stuck never holds the app's thread.
      worker.execute { send(binder, YappIpc.EVALUATE) { it.writeLong(args.generation); it.writeString(args.script) } }
      invoke.resolve(JSObject())
    }
  }

  @Command fun setVisible(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcVisibleArgs::class.java)
    activity.runOnUiThread {
      val current = surface.takeIf { args.generation == generation }
        ?: run { invoke.reject("the mini app view is not open"); return@runOnUiThread }
      current.visibility = if (args.visible) View.VISIBLE else View.INVISIBLE
      invoke.resolve(JSObject().put("visible", current.isShown))
    }
  }

  @Command fun setBounds(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcBoundsArgs::class.java)
    activity.runOnUiThread {
      val current = surface.takeIf { args.generation == generation }
        ?: run { invoke.reject("the mini app view is not open"); return@runOnUiThread }
      val box = layout(args.x, args.y, args.width, args.height)
      current.layoutParams = box
      control?.let { binder ->
        worker.execute {
          send(binder, YappIpc.RELAYOUT) { it.writeLong(args.generation); it.writeInt(box.width); it.writeInt(box.height) }
        }
      }
      invoke.resolve(JSObject())
    }
  }

  /** The hostile probe's live state (runtime-e2e harness only; Rust never calls it otherwise). */
  @Command fun snapshot(invoke: Invoke) {
    val args = invoke.parseArgs(WebxdcViewArgs::class.java)
    activity.runOnUiThread {
      val binder = control.takeIf { surface != null && args.generation == generation }
        ?: run { invoke.reject("the mini app view is not open"); return@runOnUiThread }
      snapshotWaiting = invoke
      worker.execute { send(binder, YappIpc.SNAPSHOT) { it.writeLong(args.generation) } }
    }
  }

  /** Backgrounding hides the view at once; the host closes it as well. */
  override fun onPause() {
    surface?.visibility = View.INVISIBLE
  }

  override fun onDestroy(activity: AppCompatActivity) {
    destroy()
    killYapp()
  }

  /** The Yapp process ended under an open view: Rust hears the renderer is gone and closes it. */
  private fun processGone(wanted: Long) {
    if (wanted == generation && surface != null) {
      WebxdcNative.nativeEvent(wanted, WebxdcNative.EVENT_RENDERER_GONE, "")
    }
  }

  /** Take the surface down and let go of the Yapp process's connection. */
  private fun destroy() {
    val current = surface
    surface = null
    control = null
    (current?.parent as? ViewGroup)?.removeView(current)
    connection?.let { runCatching { activity.unbindService(it) } }
    connection = null
  }

  /** The Yapp process is this app's own (same uid), so the app may end it. */
  private fun killYapp() {
    val pid = yappPid
    yappPid = 0
    if (pid > 0 && pid != Process.myPid()) Process.killProcess(pid)
  }

  private fun missingFeatures(): List<String> = REQUIRED_FEATURES.filterNot(WebViewFeature::isFeatureSupported)

  // -- The host side of `YappIpc`: the Yapp process asks, Rust answers. --

  private val hostBinder = object : Binder() {
    override fun onTransact(code: Int, data: Parcel, reply: Parcel?, flags: Int): Boolean {
      if (!YappIpc.fromThisApp()) return false
      if (code !in YappIpc.SERVE..YappIpc.SNAPSHOT_RESULT) return super.onTransact(code, data, reply, flags)
      data.enforceInterface(YappIpc.HOST)
      val wanted = data.readLong()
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
            snapshotWaiting?.resolve(JSObject().put("value", value))
            snapshotWaiting = null
          }
        }
      }
      return true
    }
  }

  /** One call to the Yapp process that waits for its answer; null when the call failed. */
  private fun call(binder: IBinder, code: Int, write: (Parcel) -> Unit): Parcel? {
    val data = Parcel.obtain()
    val reply = Parcel.obtain()
    return try {
      data.writeInterfaceToken(YappIpc.CONTROL)
      write(data)
      if (!binder.transact(code, data, reply, 0)) { reply.recycle(); return null }
      reply.readException()
      reply
    } catch (_: Exception) {
      reply.recycle()
      null
    } finally {
      data.recycle()
    }
  }

  /** One call to the Yapp process that does not wait. */
  private fun send(binder: IBinder, code: Int, write: (Parcel) -> Unit) {
    val data = Parcel.obtain()
    try {
      data.writeInterfaceToken(YappIpc.CONTROL)
      write(data)
      binder.transact(code, data, null, IBinder.FLAG_ONEWAY)
    } catch (_: Exception) {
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
