package io.yappers.app

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.MediaRecorder
import android.util.Log
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

/** Run with no active call. Acoustic dB reports need a physical speaker/mic to assess echo. */
@RunWith(AndroidJUnit4::class)
class AudioCommunicationTest {
  private fun withEngine(operation:(AudioManager,AndroidVoiceEngine)->Unit) {
    val context=InstrumentationRegistry.getInstrumentation().targetContext
    assumeTrue("Grant RECORD_AUDIO before this diagnostic",context.checkSelfPermission(Manifest.permission.RECORD_AUDIO)==PackageManager.PERMISSION_GRANTED)
    val audio=context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    val oldMode=audio.mode
    val oldSpeaker=audio.isSpeakerphoneOn
    var engine:AndroidVoiceEngine?=null
    try {
      audio.mode=AudioManager.MODE_IN_COMMUNICATION
      audio.isSpeakerphoneOn=true
      engine=AndroidVoiceEngine(0,audio,null,null)
      operation(audio,engine)
    } finally {engine?.close();audio.isSpeakerphoneOn=oldSpeaker;audio.mode=oldMode}
  }
  @Test fun communicationPresetAndSession() = withEngine { audio,engine ->
    val config=engine.communicationConfiguration()
    assertEquals(MediaRecorder.AudioSource.VOICE_COMMUNICATION,config[0])
    assertEquals(AudioAttributes.USAGE_VOICE_COMMUNICATION,config[1])
    assertTrue(config[2]>0)
    assertEquals(AudioManager.MODE_IN_COMMUNICATION,audio.mode)
    Log.i("HubVoiceAcceptance","preset=${config[0]} usage=${config[1]} mode=${audio.mode} session=${config[2]} aecAvailable=${engine.aecAvailable} aecEnabled=${engine.aecEnabled}")
  }
  @Test fun acousticSessionOnOffProbe() = withEngine { _,engine ->
    assumeTrue("Platform AEC unavailable: acoustic comparison skipped",engine.aecAvailable&&engine.aecEnabled)
    val off=engine.acousticProbe(false)
    val on=engine.acousticProbe(true)
    assertTrue(off.isFinite()&&on.isFinite())
    Log.i("HubVoiceAcceptance","aecOffRmsDb=$off aecOnRmsDb=$on deltaDb=${on-off}; physical acoustic assessment required")
  }

}
