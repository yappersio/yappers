package io.yappers.app

/**
 * One response of the mini app view as Rust frames it (`native_view.rs`): the status line, one
 * `name: value` line per header, an empty line, then the body. Pure, so it is tested on the JVM.
 */
internal class WebxdcResponse(
  val status: Int,
  val headers: Map<String, String>,
  val body: ByteArray,
) {
  /** The MIME type of `content-type`, without its parameters. */
  val mimeType: String
    get() = headers["content-type"]?.substringBefore(';')?.trim().orEmpty()
      .ifEmpty { "application/octet-stream" }

  /** The `charset` parameter of `content-type`, or null. */
  val encoding: String?
    get() = headers["content-type"]?.split(';')?.drop(1)?.map { it.trim() }
      ?.firstOrNull { it.startsWith("charset=", ignoreCase = true) }
      ?.substringAfter('=')?.trim()?.ifEmpty { null }

  /** The reason phrase `WebResourceResponse` requires to be non-empty. */
  val reason: String
    get() = when (status) {
      200 -> "OK"
      204 -> "No Content"
      404 -> "Not Found"
      405 -> "Method Not Allowed"
      else -> "Status $status"
    }

  companion object {
    /** A refusal: no body, no headers the page could use. */
    val REFUSED = WebxdcResponse(403, mapOf("content-type" to "text/plain"), ByteArray(0))

    /** Decode a framed response; null when the frame is malformed. */
    fun decode(framed: ByteArray): WebxdcResponse? {
      val end = (0 until framed.size - 1).firstOrNull { framed[it] == NL && framed[it + 1] == NL } ?: return null
      val lines = String(framed, 0, end, Charsets.UTF_8).split('\n')
      val status = lines.first().toIntOrNull()?.takeIf { it in 100..299 || it in 400..599 } ?: return null
      val headers = LinkedHashMap<String, String>()
      for (line in lines.drop(1)) {
        val colon = line.indexOf(": ")
        if (colon <= 0) return null
        headers[line.substring(0, colon)] = line.substring(colon + 2)
      }
      return WebxdcResponse(status, headers, framed.copyOfRange(end + 2, framed.size))
    }

    private const val NL = '\n'.code.toByte()
  }
}
