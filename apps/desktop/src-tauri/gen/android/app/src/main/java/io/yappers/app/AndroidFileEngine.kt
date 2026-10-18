package io.yappers.app

import android.app.Activity
import android.content.ClipData
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.system.Os
import android.system.OsConstants
import android.webkit.MimeTypeMap
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.FileProvider
import org.json.JSONObject
import java.io.File
import java.util.UUID
import java.util.concurrent.Executors

/** Main-frame, trusted-origin transport owns entry to this helper. No bytes cross JavaScript. */
class AndroidFileEngine(private val activity: ComponentActivity) {
  private val main = Handler(Looper.getMainLooper())
  private val worker = Executors.newSingleThreadExecutor()
  private val root = File(activity.cacheDir, "mobile-exports").canonicalFile
  /** The account backup is staged outside the data folder, in the app's own external cache. */
  private val externalRoot = activity.externalCacheDir?.let { File(it, "mobile-exports").canonicalFile }
  /** Copies of documents the user opened (`files.open`), read by Rust and deleted after. */
  private val imports = File(activity.cacheDir, "mobile-imports").canonicalFile
  private val maxImportBytes = 4L * 1024 * 1024
  private var pendingOpen: ((JSONObject) -> Unit)? = null
  private val documents = mutableMapOf<String, Uri>()
  private data class WriteOperation(val uri: Uri, @Volatile var cancelled: Boolean = false)
  private val writes = mutableMapOf<String, WriteOperation>()
  private var pendingPicker: ((JSONObject) -> Unit)? = null
  private var pickerActive = false
  private var pickerTimeout: Runnable? = null
  private var viewedFile: File? = null
  private var viewedUri: Uri? = null
  private var viewActive = false
  @Volatile private var closed = false
  private val ttlMs = 5 * 60 * 1000L
  private val create = activity.activityResultRegistry.register("hub-mobile-create-document", ActivityResultContracts.StartActivityForResult()) { result ->
    val callback = pendingPicker
    pendingPicker = null
    pickerActive = false
    pickerTimeout?.let { main.removeCallbacks(it) }; pickerTimeout = null
    val uri = if (result.resultCode == Activity.RESULT_OK) result.data?.data else null
    if (uri == null || uri.scheme != "content" || closed || callback == null) {
      if (uri?.scheme == "content" && (closed || callback == null)) removeDocument(uri)
      callback?.invoke(ok(JSONObject().put("destination", JSONObject.NULL).put("requestId", JSONObject.NULL)))
    } else {
      val token = UUID.randomUUID().toString()
      documents[token] = uri
      main.postDelayed({ discardDocument(token) }, ttlMs)
      callback.invoke(ok(JSONObject().put("destination", JSONObject.NULL).put("requestId", token)))
    }
  }
  private val view = activity.activityResultRegistry.register("hub-mobile-view-file", ActivityResultContracts.StartActivityForResult()) { viewActive = false; clearView() }
  private val openDocument = activity.activityResultRegistry.register("hub-mobile-open-document", ActivityResultContracts.StartActivityForResult()) { result ->
    val callback = pendingOpen ?: return@register
    pendingOpen = null
    val uri = if (result.resultCode == Activity.RESULT_OK) result.data?.data else null
    if (uri == null || uri.scheme != "content" || closed) { callback(ok(JSONObject().put("path", JSONObject.NULL))); return@register }
    worker.execute {
      val reply = try { ok(JSONObject().put("path", copyIn(uri).path)) } catch (_: TooLarge) { failure("mobile_file_too_large") } catch (_: Exception) { failure("mobile_file_read_failed") }
      main.post { callback(reply) }
    }
  }
  private class TooLarge : Exception()

  // A crash between staging and cleanup must not leave recovery words or a backup behind:
  // nothing staged outlives the run that made it, so each start clears both folders.
  init { root.mkdirs(); imports.mkdirs(); worker.execute { sweep(root); sweep(imports); externalRoot?.let { sweep(it) } } }

  /** Replies are exactly the value envelope; MainActivity adds the request id. Call on main. */
  fun handle(method: String, args: JSONObject, reply: (JSONObject) -> Unit): Boolean {
    if (method !in setOf("files.save", "files.view", "files.share", "files.open", "files.discard")) return false
    if (Looper.myLooper() != Looper.getMainLooper()) { main.post { handle(method, args, reply) }; return true }
    if (closed) { reply(failure("mobile_files_unavailable")); return true }
    try {
      when (method) {
        "files.save" -> if (args.optBoolean("prepareOnly", false)) prepare(args, reply) else write(args, reply)
        "files.view" -> open(args, reply)
        "files.share" -> share(args, reply)
        "files.open" -> {
          if (pendingOpen != null || pickerActive) { reply(failure("mobile_files_busy")); return true }
          pendingOpen = reply
          try { openDocument.launch(Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*")) }
          catch (_: Exception) { pendingOpen = null; reply(failure("mobile_file_handler_unavailable")) }
        }
        "files.discard" -> {
          val token = args.optString("requestId", "")
          writes[token]?.cancelled = true
          if (token.isNotEmpty()) discardDocument(token)
          val path = args.optString("path", "")
          if (path.isNotEmpty()) deleteStaged(checkedFile(path, false))
          reply(ok(JSONObject().put("destination", JSONObject.NULL)))
        }
      }
    } catch (_: Exception) { reply(failure("mobile_file_invalid")) }
    return true
  }

  private fun prepare(args: JSONObject, reply: (JSONObject) -> Unit) {
    if (pickerActive || documents.size >= 8) { reply(failure("mobile_files_busy")); return }
    val name = args.optString("suggestedName", "").replace(Regex("[\\\\/\\p{Cntrl}]"), "_").take(180)
    if (name.isBlank()) { reply(failure("mobile_file_invalid")); return }
    pendingPicker = reply
    pickerActive = true
    val timeout = Runnable {
      if (pendingPicker === reply) {
        pendingPicker = null
        reply(failure("android_native_timeout"))
        // Keep the registry busy until the still-visible OS prompt returns. Its late URI
        // is deleted by the callback above, rather than handed to another save operation.
      }
    }
    pickerTimeout = timeout
    main.postDelayed(timeout, ttlMs)
    try {
      create.launch(Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
        addCategory(Intent.CATEGORY_OPENABLE)
        type = mime(args.optString("mime", ""))
        putExtra(Intent.EXTRA_TITLE, name)
      })
    } catch (_: Exception) {
      pendingPicker = null; pickerActive = false
      main.removeCallbacks(timeout); pickerTimeout = null
      reply(failure("mobile_file_handler_unavailable"))
    }
  }

  private fun write(args: JSONObject, reply: (JSONObject) -> Unit) {
    if (writes.size >= 8) { reply(failure("mobile_files_busy")); return }
    val token = args.optString("requestId", "")
    val uri = documents.remove(token) ?: run { reply(failure("mobile_file_request_expired")); return }
    val file = try { checkedFile(args.getString("path")) } catch (_: Exception) {
      removeDocument(uri); reply(failure("mobile_file_invalid")); return
    }
    val operation = WriteOperation(uri)
    writes[token] = operation
    worker.execute {
      val result = try {
        if (closed || operation.cancelled) error("write cancelled")
        val expected = file.length()
        file.inputStream().use { input ->
          (activity.contentResolver.openOutputStream(uri, "wt") ?: error("output unavailable")).use { output ->
            val buffer = ByteArray(64 * 1024)
            var copied = 0L
            while (true) {
              if (closed || operation.cancelled) error("write cancelled")
              val count = input.read(buffer)
              if (count < 0) break
              copied += count
              if (copied > expected) error("source grew")
              output.write(buffer, 0, count)
            }
            if (copied != expected) error("source changed")
            output.flush()
          }
        }
        if (closed || operation.cancelled) error("write cancelled")
        // The picked document's own name, for a result line that names where it went.
        val name = try { activity.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { row ->
          if (row.moveToFirst() && !row.isNull(0)) row.getString(0) else null } } catch (_: Exception) { null }
        ok(JSONObject().put("destination", uri.toString()).put("name", name ?: JSONObject.NULL))
      } catch (_: Exception) { removeDocument(uri); failure("mobile_file_save_failed") }
      deleteStaged(file)
      main.post {
        writes.remove(token)
        if (operation.cancelled || closed) { removeDocument(uri); reply(failure("mobile_file_save_failed")) }
        else reply(result)
      }
    }
  }

  private fun open(args: JSONObject, reply: (JSONObject) -> Unit) {
    if (viewActive) { reply(failure("mobile_files_busy")); return }
    val file = checkedFile(args.getString("path"))
    val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.mobileexports", file)
    viewedFile = file; viewedUri = uri
    viewActive = true
    try {
      view.launch(Intent(Intent.ACTION_VIEW).apply {
        val declared = mime(args.optString("mime", ""))
        val resolved = if (declared == "application/octet-stream") {
          activity.contentResolver.getType(uri)?.let { mime(it) }
            ?.takeUnless { it == "application/octet-stream" }
            ?: MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.extension.lowercase(java.util.Locale.ROOT))
            ?: declared
        } else declared
        setDataAndType(uri, resolved)
        clipData = ClipData.newRawUri("", uri)
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
      })
      main.postDelayed({ if (viewedUri == uri) clearView() }, ttlMs)
      reply(ok(JSONObject().put("destination", uri.toString())))
    } catch (_: Exception) { viewActive = false; clearView(); reply(failure("mobile_file_handler_unavailable")) }
  }

  /**
   * Hands a staged file to the system share sheet (#58: Save logs). The receiving app reads it
   * later and on its own schedule, so the file is not deleted on return: the stale sweep at the
   * next start removes it with the other owned leftovers.
   */
  private fun share(args: JSONObject, reply: (JSONObject) -> Unit) {
    val file = checkedFile(args.getString("path"))
    val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.mobileexports", file)
    val title = args.optString("title", "").replace(Regex("[\\p{Cntrl}]"), " ").take(120)
    try {
      val send = Intent(Intent.ACTION_SEND).apply {
        type = mime(args.optString("mime", ""))
        putExtra(Intent.EXTRA_STREAM, uri)
        clipData = ClipData.newRawUri("", uri)
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
      }
      activity.startActivity(Intent.createChooser(send, title.ifBlank { null }))
      reply(ok(JSONObject().put("destination", uri.toString())))
    } catch (_: Exception) { deleteStaged(file); reply(failure("mobile_file_handler_unavailable")) }
  }

  private fun checkedFile(path: String, enforceReadLimit: Boolean = true): File {
    if (path.length > 4096 || path.any { it.code < 32 }) error("path")
    val supplied = File(path)
    val file = supplied.canonicalFile
    val folder = file.parentFile ?: error("parent")
    if (!supplied.isAbsolute || (folder.parentFile != root && folder.parentFile != externalRoot) || !folder.name.matches(Regex("[0-9a-f]{32}")) ||
        !OsConstants.S_ISREG(Os.lstat(supplied.path).st_mode) || !OsConstants.S_ISDIR(Os.lstat(folder.path).st_mode) ||
        !file.isFile || (enforceReadLimit && file.length() > 64L * 1024 * 1024 * 1024)) error("outside export cache")
    return file
  }

  private fun mime(value: String): String = if (value.matches(Regex("[A-Za-z0-9!#$&^_.+-]+/[A-Za-z0-9!#$&^_.+-]+"))) value else "application/octet-stream"
  private fun ok(value: JSONObject) = JSONObject().put("ok", true).put("value", value)
  private fun failure(code: String) = JSONObject().put("ok", false).put("error", code)
  private fun removeDocument(uri: Uri) {
    try { DocumentsContract.deleteDocument(activity.contentResolver, uri) } catch (_: Exception) { /* Provider owns unsupported deletion. Never report Saved. */ }
  }
  private fun discardDocument(token: String) { documents.remove(token)?.let { removeDocument(it) } }
  private fun deleteStaged(file: File) {
    try { val held = checkedFile(file.path, false); held.delete(); held.parentFile?.delete() } catch (_: Exception) { /* Stale sweep retries only owned roots. */ }
  }
  private fun clearView() {
    val uri = viewedUri; val file = viewedFile
    viewedUri = null; viewedFile = null
    try { uri?.let { activity.revokeUriPermission(it, Intent.FLAG_GRANT_READ_URI_PERMISSION) } } catch (_: Exception) { /* The OS may already have revoked the grant. */ }
    file?.let { deleteStaged(it) }
  }
  /** Deletes every staged folder of `base` (only its own `<32 hex>` folders and their files). */
  private fun sweep(base: File) {
    base.listFiles()?.forEach { folder ->
      if (folder.name.matches(Regex("[0-9a-f]{32}")) && folder.canonicalFile.parentFile == base) {
        folder.listFiles()?.forEach { file -> try { if (OsConstants.S_ISREG(Os.lstat(file.path).st_mode)) file.delete() } catch (_: Exception) {} }
        folder.delete()
      }
    }
  }

  /**
   * Copies an opened document into a fresh private folder under its own display name, keeping
   * its date, so Rust reads a bounded local file and the restore prompt names it truly.
   */
  private fun copyIn(uri: Uri): File {
    var name = "document"; var modified: Long? = null
    activity.contentResolver.query(uri, null, null, null, null)?.use { row ->
      if (row.moveToFirst()) {
        row.getColumnIndex(OpenableColumns.DISPLAY_NAME).takeIf { it >= 0 }?.let { row.getString(it) }?.let { name = it }
        row.getColumnIndex(DocumentsContract.Document.COLUMN_LAST_MODIFIED).takeIf { it >= 0 && !row.isNull(it) }?.let { modified = row.getLong(it) }
      }
    }
    name = name.replace(Regex("[\\\\/\\p{Cntrl}]"), "_").take(180).trim().trimStart('.').ifEmpty { "document" }
    val folder = File(imports, UUID.randomUUID().toString().replace("-", "")).also { it.mkdirs() }
    val file = File(folder, name)
    try {
      (activity.contentResolver.openInputStream(uri) ?: error("input")).use { input ->
        file.outputStream().use { output ->
          val buffer = ByteArray(64 * 1024); var copied = 0L
          while (true) {
            val count = input.read(buffer); if (count < 0) break
            copied += count; if (copied > maxImportBytes) throw TooLarge()
            output.write(buffer, 0, count)
          }
        }
      }
      modified?.takeIf { it > 0 }?.let { file.setLastModified(it) }
      return file
    } catch (error: Exception) { file.delete(); folder.delete(); throw error }
  }
  fun close() {
    closed = true
    writes.values.forEach { it.cancelled = true }
    pickerTimeout?.let { main.removeCallbacks(it) }; pickerTimeout = null
    pendingPicker?.invoke(failure("mobile_files_unavailable")); pendingPicker = null
    pendingOpen?.invoke(failure("mobile_files_unavailable")); pendingOpen = null; openDocument.unregister()
    documents.keys.toList().forEach { discardDocument(it) }
    clearView(); create.unregister(); view.unregister(); worker.shutdown()
  }
}
