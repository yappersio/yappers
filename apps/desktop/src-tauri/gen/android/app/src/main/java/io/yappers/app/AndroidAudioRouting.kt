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
  private val callback = object : AudioDeviceCallback() {
    override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) { if (active) { if(added.any { external(it) }) manualSpeaker=null; apply() } }
    override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) { if (active) apply() }
  }
  init { audio.registerAudioDeviceCallback(callback, Handler(Looper.getMainLooper())) }
  private fun external(device:AudioDeviceInfo)=device.type in listOf(AudioDeviceInfo.TYPE_WIRED_HEADSET,AudioDeviceInfo.TYPE_WIRED_HEADPHONES,AudioDeviceInfo.TYPE_USB_HEADSET,AudioDeviceInfo.TYPE_USB_DEVICE,AudioDeviceInfo.TYPE_BLUETOOTH_SCO,AudioDeviceInfo.TYPE_BLE_HEADSET)
  fun begin(key: Long, kind: String) {
    if (key != session) { session = key; defaultSpeaker = kind != "direct"; manualSpeaker = null }
    active = true; apply()
  }
  fun setSpeaker(value: Boolean) { manualSpeaker = value; apply() }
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
        if (target != null) { val routed=audio.setCommunicationDevice(target);selected=routed||selected;if(!routed)audio.isSpeakerphoneOn=speaker }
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
    val routed = actual ?: try { if (Build.VERSION.SDK_INT >= 31) audio.communicationDevice else null } catch (_:SecurityException){null}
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
    active = false
    if (Build.VERSION.SDK_INT >= 31 && selected) { try { audio.clearCommunicationDevice() } catch (_: Exception) { }; selected = false }
    if (scoOwned) { try { audio.stopBluetoothSco(); audio.isBluetoothScoOn = false } catch (_: Exception) { }; scoOwned = false }
    if (Build.VERSION.SDK_INT < 31) audio.isSpeakerphoneOn = false
  }
  fun close() { stop(); audio.unregisterAudioDeviceCallback(callback) }
}
