package io.yappers.app

import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.util.Log
import java.util.concurrent.atomic.AtomicBoolean

/** API26 voice communication path. Fixed mono PCM16 goes directly to bounded Rust JNI rings. */
internal class AndroidVoiceEngine(private val id: Long, audio: AudioManager, inputId: Int?, outputId: Int?) {
  private val format = AudioFormat.Builder().setSampleRate(48000).setEncoding(AudioFormat.ENCODING_PCM_16BIT).setChannelMask(AudioFormat.CHANNEL_IN_MONO).build()
  private lateinit var record: AudioRecord
  private lateinit var track: AudioTrack
  private val running = AtomicBoolean(false)
  private val capturing = AtomicBoolean(false)
  private val closed = AtomicBoolean(false)
  private var inputThread: Thread? = null
  private var outputThread: Thread? = null
  val aecAvailable: Boolean = AcousticEchoCanceler.isAvailable()
  @Volatile private var aec: AcousticEchoCanceler? = null
  val aecEnabled: Boolean get() = try { aec?.enabled == true } catch (_: Exception) { false }
  val isRunning: Boolean get() = running.get()
  val isCapturing: Boolean get() = capturing.get() && record.recordingState == AudioRecord.RECORDSTATE_RECORDING
  init {
    try {
      record = AudioRecord.Builder().setAudioSource(MediaRecorder.AudioSource.VOICE_COMMUNICATION).setAudioFormat(format)
        .setBufferSizeInBytes(maxOf(3840, AudioRecord.getMinBufferSize(48000, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT))).build()
      track = AudioTrack.Builder().setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
        .setAudioFormat(AudioFormat.Builder().setSampleRate(48000).setEncoding(AudioFormat.ENCODING_PCM_16BIT).setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build())
        .setTransferMode(AudioTrack.MODE_STREAM).setBufferSizeInBytes(maxOf(3840, AudioTrack.getMinBufferSize(48000, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT))).build()
      check(record.state == AudioRecord.STATE_INITIALIZED && track.state == AudioTrack.STATE_INITIALIZED && record.sampleRate == 48000 && track.sampleRate == 48000)
      fun device(value: Int?, direction: Int): AudioDeviceInfo? {
        if (value == null) return null
        if (value < 0) return null
        return audio.getDevices(direction).firstOrNull { it.id == value } ?: throw IllegalArgumentException("Audio device unavailable")
      }
      device(inputId, AudioManager.GET_DEVICES_INPUTS)?.let { check(record.setPreferredDevice(it)) }
      device(outputId, AudioManager.GET_DEVICES_OUTPUTS)?.let { check(track.setPreferredDevice(it)) }
      if (aecAvailable) { try { aec = AcousticEchoCanceler.create(record.audioSessionId); aec?.enabled = true } catch (_: Exception) { aec?.release(); aec=null } }
      Log.i("HubVoiceAudio", "capture preset=VOICE_COMMUNICATION usage=VOICE_COMMUNICATION session=${record.audioSessionId} aecAvailable=$aecAvailable aecEnabled=$aecEnabled")
    } catch (error: Throwable) { aec?.release(); if (::record.isInitialized) record.release(); if (::track.isInitialized) track.release(); reportFault("open", null, error); throw error }
  }
  // Instrumentation uses these exact constructed devices without Rust callbacks or raw PCM export.
  internal fun communicationConfiguration(): IntArray = intArrayOf(record.audioSource,track.audioAttributes.usage,record.audioSessionId)
  internal fun acousticProbe(enabled:Boolean): Double {
    check(!running.get()&&!closed.get())
    val effect=checkNotNull(aec)
    effect.enabled=enabled
    check(effect.enabled==enabled)
    val probe=AtomicBoolean(true)
    val tone=ShortArray(960){i->(1200.0*kotlin.math.sin(i*2.0*Math.PI*1000.0/48000.0)).toInt().toShort()}
    var writer:Thread?=null
    var square=0.0;var count=0L
    try {
      track.play();record.startRecording()
      check(record.recordingState==AudioRecord.RECORDSTATE_RECORDING)
      writer=Thread({try{while(probe.get()){if(track.write(tone,0,tone.size,AudioTrack.WRITE_BLOCKING)<=0)break}}catch(_:Exception){}},"hub-aec-probe").also{it.start()}
      val samples=ShortArray(960)
      val start=android.os.SystemClock.elapsedRealtime()
      while(android.os.SystemClock.elapsedRealtime()-start<1800){
        val n=record.read(samples,0,samples.size,AudioRecord.READ_NON_BLOCKING)
        check(n>=0)
        if(android.os.SystemClock.elapsedRealtime()-start>=300&&n>0){for(i in 0 until n){val x=samples[i].toDouble()/32768.0;square+=x*x};count+=n}
        if(n==0)Thread.sleep(5)
      }
      check(count>0)
      return 20.0*kotlin.math.log10(maxOf(1e-9,kotlin.math.sqrt(square/count)))
    } finally {probe.set(false);try{record.stop()}catch(_:Exception){};try{track.pause();track.flush();track.stop()}catch(_:Exception){};writer?.join(750);effect.enabled=true}
  }

  private external fun nativeCapture(id: Long, samples: ShortArray, count: Int)
  private external fun nativePlayback(id: Long, samples: ShortArray)
  private external fun nativeFault(id: Long, code: Int, reason: String)
  /** Codes of hub-audio-platform's one fault table: 4 permission denied, 3 device unavailable. */
  private fun faultCode(error: Throwable): Int = if (error is SecurityException) 4 else 3
  private fun deviceType(device: AudioDeviceInfo?): Int = try { device?.type ?: 0 } catch (_: Exception) { 0 }
  private fun faultReason(direction: String, value: Int?, error: Throwable): String {
    val input = deviceType(try { record.routedDevice } catch (_: Exception) { null })
    val output = deviceType(try { track.routedDevice } catch (_: Exception) { null })
    return buildString {
      append(direction)
      if (value != null && value <= 0) append(" value=").append(value)
      append(" error=").append(error.javaClass.simpleName)
      append(" input_type=").append(input)
      append(" output_type=").append(output)
    }
  }
  private fun reportFault(direction: String, value: Int?, error: Throwable) {
    try { nativeFault(id, faultCode(error), faultReason(direction, value, error)) }
    catch (_: Throwable) { Log.e("HubVoiceAudio", "Native fault callback unavailable") }
  }
  fun outputDevice(): AudioDeviceInfo? = track.routedDevice
  fun start(capture: Boolean = true) {
    check(!closed.get())
    if (!running.compareAndSet(false, true)) return
    try { track.play(); if (capture) setCapture(true) }
    catch (error: Exception) { reportFault("start", null, error); requestStop(); throw error }
    outputThread = Thread({
      val samples = ShortArray(960)
      var lastWrite: Int? = null
      try { while (running.get()) { nativePlayback(id, samples); var at = 0; while (at < samples.size && running.get()) { val count = track.write(samples, at, samples.size - at, AudioTrack.WRITE_BLOCKING); lastWrite = count; if (count <= 0) throw IllegalStateException("Playback stopped"); at += count } } }
      catch (error: Throwable) { if (running.getAndSet(false)) { reportFault("playback write", lastWrite, error); requestStop() } }
    }, "hub-android-playback").also { it.start() }
  }
  /** Serialized by the plugin IO executor; old capture thread is joined before unmuting. */
  fun setCapture(value: Boolean) {
    if (!value) {
      capturing.set(false); try { record.stop() } catch (_: Exception) { }; inputThread?.join(750); return
    }
    check(running.get() && !closed.get())
    if (capturing.get()) return
    check(inputThread?.isAlive != true)
    record.startRecording(); check(record.recordingState == AudioRecord.RECORDSTATE_RECORDING); capturing.set(true)
    inputThread = Thread({
      val samples = ShortArray(960)
      var lastRead: Int? = null
      try { while (running.get() && capturing.get()) { val count = record.read(samples, 0, samples.size, AudioRecord.READ_BLOCKING); lastRead = count; if (count < 0 && capturing.get()) throw IllegalStateException("Capture stopped"); if (count > 0 && running.get() && capturing.get()) nativeCapture(id, samples, count) } }
      catch (error: Throwable) { if (capturing.get() && running.getAndSet(false)) { reportFault("capture read", lastRead, error); requestStop() } }
    }, "hub-android-capture").also { it.start() }
  }
  fun requestStop() {
    running.set(false)
    capturing.set(false)
    try { record.stop() } catch (_: Exception) { }
    try { track.pause(); track.flush(); track.stop() } catch (_: Exception) { }
  }
  fun close() {
    if (!closed.compareAndSet(false, true)) return
    requestStop()
    inputThread?.join(750); outputThread?.join(750)
    val effect=aec; aec=null; effect?.release()
    record.release(); track.release()
  }
}
