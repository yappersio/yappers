package io.yappers.app

/**
 * The Rust side of the mini app view (`webxdc/runner/mobile/android.rs`). Every call names the
 * generation of the view it comes from; Rust drops anything from a view that is no longer current.
 */
internal object WebxdcNative {
  /** The framed response for one request, or null to refuse it (`WebxdcResponse.decode`). */
  external fun nativeServe(generation: Long, method: String, url: String): ByteArray?

  /** One bridge message from a frame of the app's origin. */
  external fun nativeMessage(generation: Long, origin: String, body: String)

  /** Whether a frame may navigate to `url`; Rust records a refusal. */
  external fun nativeNavigable(generation: Long, url: String): Boolean

  /** One refusal or page load, by `EVENT_*` code. */
  external fun nativeEvent(generation: Long, code: Int, url: String)

  const val EVENT_NEW_WINDOW = 1
  const val EVENT_DOWNLOAD = 2
  const val EVENT_PAGE_STARTED = 3
  const val EVENT_PAGE_FINISHED = 4
  /** The view's renderer crashed or the system took it: the host closes the view. */
  const val EVENT_RENDERER_GONE = 5
}
