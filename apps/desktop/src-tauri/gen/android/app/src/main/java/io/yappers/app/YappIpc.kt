package io.yappers.app

import android.os.Binder
import android.os.ParcelFileDescriptor
import android.os.Process
import java.io.InputStream

/**
 * The binder protocol between the app and its Yapp process (`:yapp`, `YappProcessService`).
 *
 * A Yapp's WebView runs in its own Android process, so a Yapp that loops, exhausts its memory or
 * crashes its renderer never touches the app's UI process: the app only sees its surface (a
 * `SurfaceControlViewHost` package shown in a `SurfaceView`) and these calls. The calls are plain
 * `Binder.transact`s with fixed codes; both services are private to this app (not exported), and
 * every transaction is refused unless it comes from this app's own uid.
 *
 * Bodies that can be large (an app file served to the Yapp) travel through a pipe, never in a
 * parcel. Control scripts are still parcelled and a failed transaction must stop the view.
 */
internal object YappIpc {
  /** The control interface the Yapp process serves (app -> Yapp). */
  const val CONTROL = "io.yappers.app.YappControl"
  const val OPEN = 1
  const val EVALUATE = 2
  const val RELAYOUT = 3
  const val CLOSE = 4
  const val SNAPSHOT = 5
  const val PID = 6

  /** The host interface the app serves (Yapp -> app, then Rust). */
  const val HOST = "io.yappers.app.YappHost"
  const val SERVE = 1
  const val MESSAGE = 2
  const val NAVIGABLE = 3
  const val EVENT = 4
  const val SNAPSHOT_RESULT = 5

  /** The largest bridge message carried: Rust drops anything over its 512 KiB bound anyway. */
  const val MAX_MESSAGE_BYTES = 512 * 1024

  // writeString copies UTF-16 into a shared 1 MiB Binder buffer. Reject a
  // script that cannot possibly fit before allocating that copy. Smaller
  // transactions can still fail under load and must be checked individually.
  fun scriptFits(script: String): Boolean = script.length < 512 * 1024

  /** The largest served file read back from a pipe: an app bundle is at most 10 MiB unpacked per file here. */
  const val MAX_SERVED_BYTES = 64 * 1024 * 1024

  /** How long the app waits for the Yapp process to answer a close before it kills it. */
  const val CLOSE_WAIT_MS = 2_000L

  /** Yapps need Android 11 (API 30) for an out-of-process surface; older devices refuse them. */
  const val MIN_SDK = 30

  /** The native refusal Rust reads as "this Android is too old for Yapps". */
  const val ANDROID_OUTDATED = "android-outdated"

  fun supported(sdk: Int): Boolean = sdk >= MIN_SDK

  /** Only this app's own processes may call either side. */
  fun fromThisApp(): Boolean = Binder.getCallingUid() == Process.myUid()

  /**
   * Read a whole stream, refusing one past `limit` bytes (null), so a confused or hostile writer
   * can never make the reader allocate without bound. Pure, so it is tested on the JVM.
   */
  fun readBounded(input: InputStream, limit: Int): ByteArray? {
    val out = java.io.ByteArrayOutputStream()
    val buffer = ByteArray(64 * 1024)
    while (true) {
      val read = input.read(buffer)
      if (read < 0) return out.toByteArray()
      if (out.size() + read > limit) return null
      out.write(buffer, 0, read)
    }
  }

  /** A pipe whose read side carries `bytes`, written on its own thread so the caller never waits. */
  fun pipeOf(bytes: ByteArray): ParcelFileDescriptor {
    val (read, write) = ParcelFileDescriptor.createPipe()
    Thread({
      runCatching { ParcelFileDescriptor.AutoCloseOutputStream(write).use { it.write(bytes) } }
    }, "yapp-serve-pipe").start()
    return read
  }
}
