package io.yappers.app

import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.core.content.FileProvider
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/** The largest APK an update downloads; the release gate checks its fixtures against it. */
private const val MAX_UPDATE_APK_BYTES = 1_073_741_824L

/** Direct APK distribution only. Transfers never run on the activity thread. */
class AndroidUpdateEngine(private val activity: MainActivity) {
  private val worker = Executors.newSingleThreadExecutor()
  private val root = File(activity.cacheDir, "updates").apply { mkdirs() }
  @Volatile private var token: AtomicBoolean? = null
  @Volatile private var connection: HttpURLConnection? = null
  @Volatile private var closed = false
  @Volatile private var downloaded = 0L
  @Volatile private var total = -1L
  @Volatile private var verified: File? = null
  private var cancelledThrough = 0L
  init { worker.execute { root.listFiles()?.forEach { it.delete() } } }

  fun handle(method: String, args: JSONObject, reply: (JSONObject) -> Unit): Boolean {
    if (!method.startsWith("updates.")) return false
    if (closed) { reply(failure("update_cancelled")); return true }
    when (method) {
      "updates.progress" -> reply(ok(JSONObject().put("downloaded", downloaded).apply { if (total > 0) put("total", total) }))
      "updates.cancel" -> { cancelledThrough = maxOf(cancelledThrough, args.optLong("operation")); token?.set(true); connection?.disconnect(); verified?.delete(); verified = null; reply(ok(JSONObject())) }
      "updates.install" -> install(reply)
      "updates.check", "updates.download" -> {
        if (method == "updates.download" && args.optLong("operation") <= cancelledThrough) { reply(failure("update_cancelled")); return true }
        if (token != null) { reply(failure("update_busy")); return true }
        val cancel = AtomicBoolean(false)
        token = cancel
        worker.execute {
          try {
            if (method == "updates.check") {
              val conn = open(args.getString("endpoint"), args.optBoolean("insecure"))
              connection = conn
              val body = conn.inputStream.use { input ->
                val bytes = java.io.ByteArrayOutputStream()
                val buffer = ByteArray(8192)
                val deadline = android.os.SystemClock.elapsedRealtime() + 25_000L
                while (true) {
                  if (cancel.get()) throw UpdateFailure("update_cancelled")
                  if (android.os.SystemClock.elapsedRealtime() > deadline) throw UpdateFailure("update_offline")
                  val count = input.read(buffer)
                  if (count < 0) break
                  if (bytes.size() + count > 1_048_576) throw UpdateFailure("update_invalid")
                  bytes.write(buffer, 0, count)
                }
                bytes.toString("UTF-8")
              }
              if (cancel.get()) throw UpdateFailure("update_cancelled")
              reply(ok(JSONObject(body)))
            } else download(args, cancel, reply)
          } catch (error: Exception) {
            reply(failure(if (cancel.get()) "update_cancelled" else when (error) {
              is UpdateFailure -> error.message ?: "update_failed"
              is java.net.SocketTimeoutException, is java.net.UnknownHostException, is java.net.ConnectException -> "update_offline"
              is org.json.JSONException, is IllegalArgumentException -> "update_invalid"
              else -> "update_failed"
            }))
          } finally { connection?.disconnect(); connection = null; token = null }
        }
      }
      else -> reply(failure("update_invalid"))
    }
    return true
  }

  private fun download(args: JSONObject, cancel: AtomicBoolean, reply: (JSONObject) -> Unit) {
    val hash = args.getString("sha256").lowercase()
    if (!hash.matches(Regex("[a-f0-9]{64}"))) throw UpdateFailure("update_invalid")
    val version = args.getString("version")
    verified?.delete(); verified = null
    val part = File(root, "update.part.apk")
    val apk = File(root, "update.apk")
    downloaded = 0; total = -1
    try {
      val conn = open(args.getString("url"), args.optBoolean("insecure"))
      connection = conn
      total = conn.contentLengthLong
      if (total > MAX_UPDATE_APK_BYTES) throw UpdateFailure("update_invalid")
      if (total > 0 && root.usableSpace < total + 16_777_216L) throw UpdateFailure("update_disk")
      val digest = MessageDigest.getInstance("SHA-256")
      val output = try { part.outputStream() } catch (_: java.io.IOException) { throw UpdateFailure("update_disk") }
      output.use { out -> conn.inputStream.use { input ->
        val buffer = ByteArray(65_536)
        val deadline = android.os.SystemClock.elapsedRealtime() + 840_000L
        while (true) {
          if (cancel.get() || closed) throw UpdateFailure("update_cancelled")
          if (android.os.SystemClock.elapsedRealtime() > deadline) throw UpdateFailure("update_offline")
          val size = try { input.read(buffer) } catch (_: java.io.IOException) { throw UpdateFailure("update_offline") }
          if (size < 0) break
          downloaded += size
          if (downloaded > MAX_UPDATE_APK_BYTES) throw UpdateFailure("update_invalid")
          try { out.write(buffer, 0, size) } catch (_: java.io.IOException) { throw UpdateFailure("update_disk") }
          digest.update(buffer, 0, size)
        }
      } }
      if (total >= 0 && downloaded != total) throw UpdateFailure("update_offline")
      val actual = digest.digest().joinToString("") { "%02x".format(it.toInt() and 255) }
      if (!MessageDigest.isEqual(actual.toByteArray(), hash.toByteArray())) throw UpdateFailure("update_sha256")
      @Suppress("DEPRECATION")
      val archive = activity.packageManager.getPackageArchiveInfo(part.absolutePath, 0) ?: throw UpdateFailure("update_invalid")
      @Suppress("DEPRECATION")
      val installed = activity.packageManager.getPackageInfo(activity.packageName, 0)
      @Suppress("DEPRECATION")
      if (archive.packageName != activity.packageName || archive.versionName != version || archive.versionCode <= installed.versionCode) throw UpdateFailure("update_invalid")
      if (cancel.get() || closed) throw UpdateFailure("update_cancelled")
      apk.delete()
      if (!part.renameTo(apk)) throw UpdateFailure("update_disk")
      verified = apk
      // A cancellation racing the final rename must never leave an installable file.
      if (cancel.get() || closed) { verified = null; apk.delete(); throw UpdateFailure("update_cancelled") }
      reply(ok(JSONObject()))
    } finally { part.delete() }
  }

  private fun install(reply: (JSONObject) -> Unit) {
    val apk = verified
    if (token != null || apk == null || !apk.isFile) { reply(failure("update_installer")); return }
    activity.runOnUiThread {
      try {
        if (!activity.packageManager.canRequestPackageInstalls()) {
          activity.startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${activity.packageName}")))
        } else {
          val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.updates", apk)
          activity.startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(uri, "application/vnd.android.package-archive")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
        }
        reply(ok(JSONObject()))
      } catch (_: Exception) { reply(failure("update_installer")) }
    }
  }

  private fun checkedUrl(value: String, insecure: Boolean): URL {
    val url = URL(value)
    val local = url.host in setOf("localhost", "127.0.0.1", "10.0.2.2")
    if (url.userInfo != null || (url.protocol != "https" && !(insecure && (BuildConfig.DEBUG || BuildConfig.HUB_RELEASE_BENCHMARK) && local && url.protocol == "http"))) throw UpdateFailure("update_invalid")
    return url
  }
  private fun open(value: String, insecure: Boolean): HttpURLConnection {
    var url = checkedUrl(value, insecure)
    repeat(6) {
      val conn = url.openConnection() as HttpURLConnection
      connection = conn
      conn.connectTimeout = 15_000; conn.readTimeout = 30_000; conn.instanceFollowRedirects = false
      conn.setRequestProperty("Accept", "application/json, application/octet-stream")
      try {
        val status = conn.responseCode
        if (status in 200..299) return conn
        if (status in setOf(301, 302, 303, 307, 308)) {
          val next = URL(url, conn.getHeaderField("Location") ?: throw UpdateFailure("update_invalid"))
          if (url.protocol == "https" && next.protocol != "https") throw UpdateFailure("update_invalid")
          url = checkedUrl(next.toString(), insecure)
          conn.disconnect()
        } else throw UpdateFailure("update_offline")
      } catch (e: Exception) { conn.disconnect(); throw e }
    }
    throw UpdateFailure("update_invalid")
  }
  fun close() { closed = true; token?.set(true); connection?.disconnect(); worker.shutdownNow() }
  private fun ok(value: JSONObject) = JSONObject().put("ok", true).put("value", value)
  private fun failure(code: String) = JSONObject().put("ok", false).put("error", code)
  private class UpdateFailure(code: String) : Exception(code)
}
