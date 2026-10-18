package io.yappers.app

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.graphics.Matrix
import android.graphics.SurfaceTexture
import android.hardware.camera2.*
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import android.util.Size
import android.view.Surface
import android.view.TextureView
import androidx.core.content.ContextCompat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.nio.charset.StandardCharsets

/** Camera buffers stay native, are bounded, and are never saved or uploaded. */
internal class Camera2QrSession(
  private val context: Context,
  private val preview: TextureView,
  private val found: (String) -> Unit,
  private val failed: (String) -> Unit,
) {
  private val main = Handler(Looper.getMainLooper())
  private val manager = context.getSystemService(CameraManager::class.java)
  @Volatile private var stopped = true
  @Volatile private var generation = 0
  private var device: CameraDevice? = null
  private var capture: CameraCaptureSession? = null
  private var reader: ImageReader? = null
  private var surface: Surface? = null
  private var worker: HandlerThread? = null
  private var lastDecode = 0L
  /** The visible share of the sensor frame's width and height (`transformPreview`). */
  @Volatile private var cropWidth = 1f
  @Volatile private var cropHeight = 1f

  fun start(texture: SurfaceTexture) {
    stop()
    if (ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
      failed("qr_permission_denied"); return
    }
    stopped = false
    val epoch = generation
    try {
      val id = manager.cameraIdList.firstOrNull {
        manager.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_BACK
      } ?: manager.cameraIdList.firstOrNull() ?: run { fail("qr_camera_unavailable", epoch); return }
      val characteristics = manager.getCameraCharacteristics(id)
      val sizes = characteristics.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
        ?: run { fail("qr_camera_unavailable", epoch); return }
      val imageSize = boundedSize(sizes.getOutputSizes(ImageFormat.YUV_420_888))
        ?: run { fail("qr_camera_unavailable", epoch); return }
      val previewSize = boundedSize(sizes.getOutputSizes(SurfaceTexture::class.java))
        ?: run { fail("qr_camera_unavailable", epoch); return }
      val thread = HandlerThread("YappersQrFrames").apply { start() }
      worker = thread
      val frames = ImageReader.newInstance(imageSize.width, imageSize.height, ImageFormat.YUV_420_888, 2)
      reader = frames
      frames.setOnImageAvailableListener({ imageReader -> decodeLatest(imageReader, epoch) }, Handler(thread.looper))
      texture.setDefaultBufferSize(previewSize.width, previewSize.height)
      val output = Surface(texture)
      surface = output
      transformPreview(previewSize, characteristics)
      val outputs = listOf(output, frames.surface)
      manager.openCamera(id, object : CameraDevice.StateCallback() {
        override fun onOpened(camera: CameraDevice) {
          if (stopped || epoch != generation) { camera.close(); return }
          device = camera
          try {
          @Suppress("DEPRECATION")
          camera.createCaptureSession(outputs, object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(session: CameraCaptureSession) {
              if (stopped || epoch != generation) { session.close(); return }
              capture = session
              try {
                val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                  addTarget(output); addTarget(frames.surface)
                  val modes = characteristics.get(CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES) ?: intArrayOf()
                  if (CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE in modes)
                    set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                }.build()
                session.setRepeatingRequest(request, null, main)
              } catch (_: Exception) { fail("qr_camera_unavailable", epoch) }
            }
            override fun onConfigureFailed(session: CameraCaptureSession) { session.close(); fail("qr_camera_unavailable", epoch) }
          }, main)
          } catch (_: SecurityException) { fail("qr_permission_denied", epoch) }
            catch (_: Exception) { fail("qr_camera_unavailable", epoch) }
        }
        override fun onDisconnected(camera: CameraDevice) { camera.close(); fail("qr_camera_unavailable", epoch) }
        override fun onError(camera: CameraDevice, error: Int) { camera.close(); fail("qr_camera_unavailable", epoch) }
      }, main)
    } catch (_: SecurityException) { fail("qr_permission_denied", epoch) }
      catch (_: Exception) { fail("qr_camera_unavailable", epoch) }
  }

  private fun boundedSize(sizes: Array<Size>?): Size? = sizes?.filter {
    it.width > 0 && it.height > 0 && it.width.toLong() * it.height <= 1280L * 720
  }?.minByOrNull { kotlin.math.abs(it.width.toLong() * it.height - 640L * 480) }

  private fun decodeLatest(images: ImageReader, epoch: Int) {
    val image = try { images.acquireLatestImage() } catch (_: IllegalStateException) { null } ?: return
    var luminance: ByteArray? = null
    try {
      if (stopped || epoch != generation) return
      val now = SystemClock.elapsedRealtime()
      if (now - lastDecode < 125) return // At most eight decodes per second.
      lastDecode = now
      val width = image.width; val height = image.height
      if (width <= 0 || height <= 0 || width.toLong() * height > 1280L * 720) return
      val plane = image.planes[0]
      val buffer = plane.buffer.duplicate()
      val offset = buffer.position()
      val stride = plane.rowStride; val pixel = plane.pixelStride
      if (stride <= 0 || pixel <= 0 || pixel > 4) return
      if (offset + (height - 1L) * stride + (width - 1L) * pixel >= buffer.limit()) return
      val bytes = ByteArray(width * height)
      luminance = bytes
      for (y in 0 until height) for (x in 0 until width) bytes[y * width + x] = buffer.get(offset + y * stride + x * pixel)
      val cropW = (width * cropWidth).toInt().coerceIn(1, width)
      val cropH = (height * cropHeight).toInt().coerceIn(1, height)
      val source = PlanarYUVLuminanceSource(bytes, width, height, (width - cropW) / 2, (height - cropH) / 2, cropW, cropH, false)
      val decoder = QRCodeReader()
      val text = try {
        decoder.decode(BinaryBitmap(HybridBinarizer(source)), mapOf(DecodeHintType.TRY_HARDER to true)).text
      } finally { decoder.reset() }
      if (text.isBlank() || text.length > 9000 || text.toByteArray(StandardCharsets.UTF_8).size > 9000) return
      main.post { if (!stopped && epoch == generation) found(text) }
    } catch (_: ReaderException) { /* Ordinary frames need not contain a QR code. */ }
      catch (_: Exception) { /* A malformed/truncated frame is discarded, not logged. */ }
    finally { luminance?.fill(0); image.close() }
  }

  /**
   * The SurfaceTexture already turns the sensor image to the display's natural orientation, so
   * the preview only turns back the display's own rotation (as Camera2Basic does), then fills the
   * view at one scale. The decoder reads only the part of the frame this leaves visible.
   */
  private fun transformPreview(size: Size, characteristics: CameraCharacteristics) {
    val width = preview.width.toFloat(); val height = preview.height.toFloat()
    if (width <= 0 || height <= 0) return
    @Suppress("DEPRECATION")
    val degrees = when (preview.display?.rotation) { Surface.ROTATION_90 -> 90; Surface.ROTATION_180 -> 180; Surface.ROTATION_270 -> 270; else -> 0 }
    val sensor = characteristics.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 0
    // The content as the TextureView receives it: the buffer in the natural orientation.
    val contentWidth = (if (sensor % 180 == 0) size.width else size.height).toFloat()
    val contentHeight = (if (sensor % 180 == 0) size.height else size.width).toFloat()
    val angle = (360 - degrees) % 360
    val shownWidth = if (angle % 180 == 0) contentWidth else contentHeight
    val shownHeight = if (angle % 180 == 0) contentHeight else contentWidth
    val scale = maxOf(width / shownWidth, height / shownHeight)
    val desired = Matrix().apply {
      postTranslate(-contentWidth / 2f, -contentHeight / 2f)
      postRotate(angle.toFloat()); postScale(scale, scale); postTranslate(width / 2f, height / 2f)
    }
    val inverse = Matrix()
    Matrix().apply { setScale(width / contentWidth, height / contentHeight) }.invert(inverse)
    preview.setTransform(Matrix().apply { setConcat(desired, inverse) })
    // Visible share of each screen axis, mapped onto the sensor frame's axes.
    val visibleX = (width / scale / shownWidth).coerceIn(0.1f, 1f)
    val visibleY = (height / scale / shownHeight).coerceIn(0.1f, 1f)
    val swapped = ((sensor - degrees + 360) % 180) != 0
    cropWidth = if (swapped) visibleY else visibleX
    cropHeight = if (swapped) visibleX else visibleY
  }

  private fun fail(code: String, epoch: Int) {
    main.post { if (!stopped && epoch == generation) { stop(); failed(code) } }
  }
  fun stop() {
    stopped = true; generation += 1; lastDecode = 0
    try { capture?.stopRepeating() } catch (_: Exception) { }
    capture?.close(); capture = null
    device?.close(); device = null
    reader?.close(); reader = null
    surface?.release(); surface = null
    worker?.quitSafely(); worker = null
  }
}
