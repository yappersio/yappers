package io.yappers.app

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class WebxdcRunnerTest {
  private fun framed(head: String, body: String) = (head + "\n\n").toByteArray() + body.toByteArray()

  @Test fun aFramedResponseDecodesStatusHeadersAndBody() {
    val response = WebxdcResponse.decode(framed(
      "200\ncontent-type: text/html; charset=utf-8\ncontent-security-policy: default-src 'self'",
      "<p>a\n\nb</p>",
    ))!!
    assertEquals(200, response.status)
    assertEquals("text/html", response.mimeType)
    assertEquals("utf-8", response.encoding)
    assertEquals("default-src 'self'", response.headers["content-security-policy"])
    assertArrayEquals("<p>a\n\nb</p>".toByteArray(), response.body)
    assertEquals("OK", response.reason)
  }

  @Test fun aResponseWithoutCharsetOrTypeStillHasAMimeType() {
    val image = WebxdcResponse.decode(framed("404\ncontent-type: image/png", ""))!!
    assertEquals("image/png", image.mimeType)
    assertNull(image.encoding)
    assertEquals("Not Found", image.reason)
    val bare = WebxdcResponse.decode(framed("204", ""))!!
    assertEquals("application/octet-stream", bare.mimeType)
    assertEquals(0, bare.body.size)
  }

  @Test fun aMalformedFrameIsRefused() {
    assertNull(WebxdcResponse.decode(framed("302", "")))
    assertNull(WebxdcResponse.decode("200\ncontent-type: text/plain".toByteArray()))
    assertNull(WebxdcResponse.decode(framed("abc", "")))
    assertNull(WebxdcResponse.decode(framed("99", "")))
    assertNull(WebxdcResponse.decode(framed("200\nno-separator", "")))
    assertNull(WebxdcResponse.decode(ByteArray(0)))
  }

  @Test fun crashReportsKeepBoundedCodeLocationsWithoutMessagesOrPaths() {
    val cause = IllegalStateException("private message")
    cause.stackTrace = Array(100) { StackTraceElement("Example", "run", "private path", it) }
    val report = crashRecord("yapp", RuntimeException("secret", cause), 123)
    assertTrue(report.contains("Android yapp at 123 ms"))
    assertTrue(report.contains("IllegalStateException"))
    assertTrue(report.contains("Example.run:15"))
    assertFalse(report.contains("Example.run:16"))
    assertFalse(report.contains("private"))
    assertFalse(report.contains("secret"))
  }

  @Test fun theRefusalCarriesNothing() {
    assertEquals(403, WebxdcResponse.REFUSED.status)
    assertEquals(0, WebxdcResponse.REFUSED.body.size)
  }

  @Test fun aCssBoxBecomesDevicePixelsOverTheMainView() {
    assertEquals(WebxdcBox(10 + 30, 20 + 90, 750, 1500), WebxdcBox.of(12.0, 36.0, 300.0, 600.0, 2.5f, 10, 20))
    assertEquals(WebxdcBox(0, 0, 1, 1), WebxdcBox.of(0.0, 0.0, 0.1, 0.1, 1f, 0, 0))
  }

  @Test fun aServedBodyIsReadWholeButNeverPastItsBound() {
    val body = ByteArray(200_000) { (it % 251).toByte() }
    assertArrayEquals(body, YappIpc.readBounded(body.inputStream(), body.size))
    assertNull(YappIpc.readBounded(body.inputStream(), body.size - 1))
    assertArrayEquals(ByteArray(0), YappIpc.readBounded(ByteArray(0).inputStream(), 0))
  }

  @Test fun scriptsThatWouldFillBinderAreRejectedBeforeParcelAllocation() {
    assertTrue(YappIpc.scriptFits("ok"))
    assertFalse(YappIpc.scriptFits("a".repeat(512 * 1024)))
    assertFalse(YappIpc.scriptFits("🌐".repeat(256 * 1024)))
    // Two bytes a character, in the half of the 1 MiB buffer one-way calls share.
    assertTrue(YappIpc.INLINE_SCRIPT_CHARS * 2 < 512 * 1024)
    assertFalse(YappIpc.scriptFits("a".repeat(YappIpc.INLINE_SCRIPT_CHARS + 1)))
  }

  @Test fun aScriptPastTheInlineBoundTravelsWholeThroughAPipeOrIsRefused() {
    val script = "é🌐".repeat(100_000)
    val bytes = YappIpc.pipedScript(script)!!
    assertEquals(script, String(YappIpc.readBounded(bytes.inputStream(), YappIpc.MAX_SCRIPT_BYTES)!!, Charsets.UTF_8))
    assertNull(YappIpc.pipedScript("aaa", 2))
    assertNull(YappIpc.pipedScript("ééé", 5))
  }

  @Test fun yappsNeedAndroidElevenForTheirOwnProcess() {
    assertFalse(YappIpc.supported(29))
    assertTrue(YappIpc.supported(30))
    assertTrue(YappIpc.supported(36))
  }
}
