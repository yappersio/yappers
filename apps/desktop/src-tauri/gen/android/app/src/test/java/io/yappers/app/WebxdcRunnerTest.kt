package io.yappers.app

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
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
    assertNull(WebxdcResponse.decode("200\ncontent-type: text/plain".toByteArray()))
    assertNull(WebxdcResponse.decode(framed("abc", "")))
    assertNull(WebxdcResponse.decode(framed("99", "")))
    assertNull(WebxdcResponse.decode(framed("200\nno-separator", "")))
    assertNull(WebxdcResponse.decode(ByteArray(0)))
  }

  @Test fun theRefusalCarriesNothing() {
    assertEquals(403, WebxdcResponse.REFUSED.status)
    assertEquals(0, WebxdcResponse.REFUSED.body.size)
  }

  @Test fun aCssBoxBecomesDevicePixelsOverTheMainView() {
    assertEquals(WebxdcBox(10 + 30, 20 + 90, 750, 1500), WebxdcBox.of(12.0, 36.0, 300.0, 600.0, 2.5f, 10, 20))
    assertEquals(WebxdcBox(0, 0, 1, 1), WebxdcBox.of(0.0, 0.0, 0.1, 0.1, 1f, 0, 0))
  }
}
