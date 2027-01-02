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
 * Bodies that can be large (an app file served to the Yapp, a script that hands it a large state)
 * travel through a pipe, never in a parcel.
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
  /** `EVALUATE` with the script's UTF-8 bytes in a pipe. */
  const val EVALUATE_PIPE = 7

  /** The host interface the app serves (Yapp -> app, then Rust). */
  const val HOST = "io.yappers.app.YappHost"
  const val SERVE = 1
  const val MESSAGE = 2
  const val NAVIGABLE = 3
  const val EVENT = 4
  const val SNAPSHOT_RESULT = 5

  /** The largest bridge message carried: Rust drops anything over its 512 KiB bound anyway. */
  const val MAX_MESSAGE_BYTES = 512 * 1024

  /**
   * The longest script parcelled with its transaction. writeString copies UTF-16 into the shared
   * 1 MiB Binder buffer, of which one-way calls get half; a longer script goes through a pipe.
   */
  const val INLINE_SCRIPT_CHARS = 128 * 1024

  fun scriptFits(script: String): Boolean = script.length <= INLINE_SCRIPT_CHARS

  /** The largest script a pipe carries into the Yapp process, in UTF-8 bytes. */
  const val MAX_SCRIPT_BYTES = 64 * 1024 * 1024

  /**
   * The bytes of a script for a pipe, or null for one past its bound. A character takes at most
   * three bytes, so a script that cannot fit is refused before it is copied. Pure, tested on the JVM.
   */
  fun pipedScript(script: String, limit: Int = MAX_SCRIPT_BYTES): ByteArray? {
    if (script.length > limit) return null
    return script.toByteArray(Charsets.UTF_8).takeIf { it.size <= limit }
  }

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
