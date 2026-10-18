package io.yappers.app

import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper

/** One call's output preference; external communication headsets win while the choice is automatic. */
internal class AndroidAudioRouting(private val audio: AudioManager) {
  private var session = 0L
  private var defaultSpeaker = false
  private var manualSpeaker: Boolean? = null
  private var active = false
  private var scoOwned = false
  private var selected = false
  private val main = Handler(Looper.getMainLooper())
  /** Route requests waiting for the system to report the device they asked for (#9). */
  private val waiting = mutableListOf<() -> Unit>()
  private var settleTimeout: Runnable? = null
  private var requested: AudioDeviceInfo? = null
  private val deviceChanged: Any? = if (Build.VERSION.SDK_INT >= 31) AudioManager.OnCommunicationDeviceChangedListener { settle() } else null
  private val callback = object : AudioDeviceCallback() {
    override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) { if (active) { if(added.any { external(it) }) manualSpeaker=null; apply() } }
    override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) { if (active) apply() }
  }
  init {
    audio.registerAudioDeviceCallback(callback, main)
    if (Build.VERSION.SDK_INT >= 31) audio.addOnCommunicationDeviceChangedListener({ main.post(it) }, deviceChanged as AudioManager.OnCommunicationDeviceChangedListener)
  }
  private fun external(device:AudioDeviceInfo)=device.type in listOf(AudioDeviceInfo.TYPE_WIRED_HEADSET,AudioDeviceInfo.TYPE_WIRED_HEADPHONES,AudioDeviceInfo.TYPE_USB_HEADSET,AudioDeviceInfo.TYPE_USB_DEVICE,AudioDeviceInfo.TYPE_BLUETOOTH_SCO,AudioDeviceInfo.TYPE_BLE_HEADSET)
  fun begin(key: Long, kind: String) {
    if (key != session) { session = key; defaultSpeaker = kind != "direct"; manualSpeaker = null }
    active = true; apply()
  }
  /**
   * Asks for the speaker (or not) and calls `done` once the system routes there. Routing is
   * asynchronous from API 31: `done` waits for the device-changed callback, at most
   * [SETTLE_MS], so the readback after it names the new device rather than the old one.
   */
  fun setSpeaker(value: Boolean, done: () -> Unit) {
    manualSpeaker = value; requested = null; apply()
    val target = requested
    if (Build.VERSION.SDK_INT < 31 || !active || target == null || routedTo(target)) { done(); return }
    waiting += done
    if (settleTimeout == null) settleTimeout = Runnable { settleTimeout = null; release() }.also { main.postDelayed(it, SETTLE_MS) }
  }
  private fun routedTo(target: AudioDeviceInfo): Boolean = Build.VERSION.SDK_INT >= 31 &&
    try { audio.communicationDevice?.id == target.id } catch (_: SecurityException) { false }
  private fun settle() { val target = requested; if (waiting.isNotEmpty() && (target == null || routedTo(target))) release() }
  private fun release() {
    settleTimeout?.let { main.removeCallbacks(it) }; settleTimeout = null
    val ready = waiting.toList(); waiting.clear(); ready.forEach { it() }
  }
  @Suppress("DEPRECATION") private fun apply() {
    if (!active) return
    try {
      val devices = if (Build.VERSION.SDK_INT >= 31) audio.availableCommunicationDevices else audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS).toList()
      val external = devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_WIRED_HEADSET || it.type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES || it.type == AudioDeviceInfo.TYPE_USB_HEADSET || it.type == AudioDeviceInfo.TYPE_USB_DEVICE }
        ?: devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO || (Build.VERSION.SDK_INT >= 31 && it.type == AudioDeviceInfo.TYPE_BLE_HEADSET) }
      val speaker = manualSpeaker == true || (manualSpeaker == null && external == null && defaultSpeaker)
      if (Build.VERSION.SDK_INT >= 31) {
        val target = if (speaker) devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
          else external ?: devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE }
        if (target != null) { val routed=audio.setCommunicationDevice(target);selected=routed||selected;requested=if(routed)target else null;if(!routed)audio.isSpeakerphoneOn=speaker }
      } else {
        val bluetooth = !speaker && external?.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO
        if (bluetooth && !scoOwned) { audio.startBluetoothSco(); audio.isBluetoothScoOn = true; scoOwned = true }
        if (!bluetooth && scoOwned) { audio.stopBluetoothSco(); scoOwned = false }
        audio.isSpeakerphoneOn = speaker
      }
    } catch (_: SecurityException) { } // The returned actual device and permission flag tell the UI.
  }
  @Suppress("DEPRECATION") fun device(actual: AudioDeviceInfo?): String? {
    if (!active) return null
    // The communication device is what the system routes the call to; the track follows it later.
    val routed = (try { if (Build.VERSION.SDK_INT >= 31) audio.communicationDevice else null } catch (_:SecurityException){null}) ?: actual
    return when (routed?.type) {
      AudioDeviceInfo.TYPE_BUILTIN_SPEAKER -> "speaker"
      AudioDeviceInfo.TYPE_BUILTIN_EARPIECE -> "earpiece"
      AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_DEVICE -> "wired"
      AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_BLE_HEADSET -> "bluetooth"
      null -> if (audio.isBluetoothScoOn) "bluetooth" else if (audio.isSpeakerphoneOn) "speaker" else "earpiece"
      else -> "other"
    }
  }
  @Suppress("DEPRECATION") fun stop() {
    active = false; requested = null; release()
    if (Build.VERSION.SDK_INT >= 31 && selected) { try { audio.clearCommunicationDevice() } catch (_: Exception) { }; selected = false }
    if (scoOwned) { try { audio.stopBluetoothSco(); audio.isBluetoothScoOn = false } catch (_: Exception) { }; scoOwned = false }
    if (Build.VERSION.SDK_INT < 31) audio.isSpeakerphoneOn = false
  }
  fun close() {
    stop(); audio.unregisterAudioDeviceCallback(callback)
    if (Build.VERSION.SDK_INT >= 31) audio.removeOnCommunicationDeviceChangedListener(deviceChanged as AudioManager.OnCommunicationDeviceChangedListener)
  }
  private companion object { const val SETTLE_MS = 1_500L }
}
