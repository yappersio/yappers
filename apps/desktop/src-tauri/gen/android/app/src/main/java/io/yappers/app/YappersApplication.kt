package io.yappers.app

import android.app.Application
import android.os.Build
import android.webkit.WebView

/** Runs in every process before any activity or service. Never start Tauri here. */
class YappersApplication : Application() {
  var yappDirectoryReady = false
    private set

  override fun onCreate() {
    super.onCreate()
    val suffix = if (Build.VERSION.SDK_INT >= 28) Application.getProcessName().substringAfter(':', "") else ""
    val yapp = suffix in setOf("yapp", "yapp2", "yapp3", "yapp4")
    val previous = Thread.getDefaultUncaughtExceptionHandler()
    val process = if (yapp) "yapp" else "main"
    Thread.setDefaultUncaughtExceptionHandler { thread, error ->
      try {
        runCatching {
          val record = crashRecord(process, error, System.currentTimeMillis())
          openFileOutput("last-$process.crash", MODE_PRIVATE).use {
            it.write(record.toByteArray())
            it.fd.sync()
          }
        }
      } finally {
        previous?.uncaughtException(thread, error)
      }
    }
    if (yapp && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      yappDirectoryReady = runCatching { WebView.setDataDirectorySuffix(suffix) }.isSuccess
    }
  }
}

// Exception messages, thread names and paths can contain user data. Keep types and code locations only.
internal fun crashRecord(process: String, error: Throwable, time: Long): String = buildString {
  appendLine("Android $process at $time ms")
  generateSequence(error) { it.cause }.take(4).forEach { cause ->
    appendLine(cause.javaClass.name.take(160))
    cause.stackTrace.take(16).forEach { frame ->
      appendLine("  ${frame.className.take(160)}.${frame.methodName.take(80)}:${frame.lineNumber}")
    }
  }
}
