package io.yappers.app

import android.Manifest
import android.content.pm.PackageManager
import android.os.Handler
import android.os.Looper
import android.os.Bundle
import android.os.SystemClock
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.res.Configuration
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.net.Uri
import java.lang.ref.WeakReference
import java.util.Locale

/** Started while the activity is resumed, before opening microphone streams. Never auto-rejoins. */
class AndroidVoiceService : Service() {
  companion object {
    @Volatile private var current:WeakReference<AndroidVoiceService>?=null
    fun updateIfCurrent(key:Long,muted:Boolean,idle:Boolean,capture:Boolean){current?.get()?.let{service->if(service.key==key&&!service.ending){service.muted=muted;service.idle=idle;service.capture=capture;service.refresh()}}}
    fun stopIfCurrent(key:Long){current?.get()?.let{service->if(service.key==key){service.ending=true;service.generation+=1;service.cancelStartup();service.handler.removeCallbacks(service.privacyWatchdog);service.stopSelfResult(service.lastStart)}}}
    fun refreshLocale(){current?.get()?.let{service->if(!service.ending&&service.key>0)service.refresh()}}
    /** H5: whether a voice notice can be shown at all; the plugin asks before it starts the service. */
    fun noticeAllowed(context:android.content.Context):Boolean{
      val manager=context.getSystemService(NotificationManager::class.java)
      return context.checkSelfPermission(Manifest.permission.RECORD_AUDIO)==PackageManager.PERMISSION_GRANTED&&
        manager.areNotificationsEnabled()&&
        manager.getNotificationChannel("hub_voice")?.importance?.let{it==NotificationManager.IMPORTANCE_NONE}!=true&&
        (Build.VERSION.SDK_INT<33||context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)==PackageManager.PERMISSION_GRANTED)
    }
  }
  private var key = 0L
  private var kind = "space"
  private var muted = false
  private var idle = false
  private var capture = false
  private var ending = false
  private var lastStart = 0
  private var requested=false
  private var observed=false
  private var generation=0L
  private var destroyed=false
  private var startupPoll:Runnable?=null
  private val handler=Handler(Looper.getMainLooper())
  private val privacyWatchdog=object:Runnable{
    override fun run(){
      if(ending||destroyed||!observed||key<=0)return
      if(!privacyAvailable(requireNotice=true)){endCurrent();return}
      handler.postDelayed(this,2000)
    }
  }
  private fun privacyAvailable(requireNotice:Boolean=false):Boolean{
    val manager=getSystemService(NotificationManager::class.java)
    return checkSelfPermission(Manifest.permission.RECORD_AUDIO)==PackageManager.PERMISSION_GRANTED&&
      manager.areNotificationsEnabled()&&
      manager.getNotificationChannel("hub_voice")?.importance?.let{it>NotificationManager.IMPORTANCE_NONE}==true&&
      (Build.VERSION.SDK_INT<33||checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)==PackageManager.PERMISSION_GRANTED)&&
      (!requireNotice||noticePresent(manager))
  }
  private fun noticePresent(manager:NotificationManager=getSystemService(NotificationManager::class.java))=
    manager.activeNotifications.any{it.id==830&&it.tag==null&&it.notification.channelId=="hub_voice"&&
      it.notification.extras.getLong("hub_voice_session",0)==key&&it.notification.extras.getLong("hub_voice_generation",-1)==generation}
  private fun cancelStartup(){startupPoll?.let{handler.removeCallbacks(it)};startupPoll=null}
  private fun observeStartup(){
    cancelStartup()
    val expectedKey=key;val expectedGeneration=generation
    val deadline=SystemClock.elapsedRealtime()+2000
    val poll=object:Runnable{
      override fun run(){
        if(ending||destroyed||expectedKey!=key||expectedGeneration!=generation)return
        try{
          if(!privacyAvailable()||SystemClock.elapsedRealtime()>=deadline){AndroidAudioPlugin.serviceFailed(expectedKey);endCurrent();return}
          if(noticePresent()){
            observed=true;startupPoll=null
            AndroidAudioPlugin.serviceStarted(expectedKey)
            handler.removeCallbacks(privacyWatchdog);handler.postDelayed(privacyWatchdog,2000)
          }else handler.postDelayed(this,50)
        }catch(_:Exception){AndroidAudioPlugin.serviceFailed(expectedKey);endCurrent()}
      }
    }
    startupPoll=poll;handler.post(poll)
  }
  private fun endCurrent(){
    if(ending)return
    ending=true;generation+=1;cancelStartup();handler.removeCallbacks(privacyWatchdog)
    if(key>0)AndroidAudioPlugin.action(key,0)
    stopSelfResult(lastStart)
  }
  private fun refresh(){
    // Metadata may arrive while AMS is still publishing the first notice. It cannot grant
    // capture or repeatedly repost a notice until the original generation was observed.
    if(!observed){if(requested&&!privacyAvailable())endCurrent();return}
    try{show()}catch(_:Exception){endCurrent()}
  }

  override fun onBind(intent: Intent?): IBinder? = null
  override fun onCreate(){super.onCreate();current=WeakReference(this)}
  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    lastStart=startId
    val expected = intent?.getLongExtra("sessionKey", 0) ?: 0
    if(intent?.action!=null&&key==0L){ending=true;satisfyForeground();stopSelfResult(startId);return START_NOT_STICKY}
    when (intent?.action) {
      "end" -> if (expected == key && key > 0) endCurrent()
      "stop" -> if(expected==key){ending=true;stopSelfResult(startId)}
      "mute" -> if (expected == key && key > 0) AndroidAudioPlugin.action(key, 2)
      "update" -> if (expected == key) { muted=intent.getBooleanExtra("muted", false); idle=intent.getBooleanExtra("idle", false); refresh() }
      else -> {
        ending=false
        cancelStartup();handler.removeCallbacks(privacyWatchdog)
        generation+=1;requested=false;observed=false;idle=false;capture=false
        key=expected;kind=intent?.getStringExtra("kind") ?: "space";muted=intent?.getBooleanExtra("muted",false) ?: false
        if (key <= 0) { ending=true;satisfyForeground();stopSelf();return START_NOT_STICKY }
        try { show(); observeStartup() }
        catch (_: Exception) { satisfyForeground();AndroidAudioPlugin.serviceFailed(key);endCurrent() }
      }
    }
    return START_NOT_STICKY
  }
  private fun show() {
    val manager=getSystemService(NotificationManager::class.java)
    val locale=getSharedPreferences("voice_ui",MODE_PRIVATE).getString("locale",null)
    val strings=if(locale=="en"||locale=="tr")createConfigurationContext(Configuration(resources.configuration).apply{setLocale(Locale.forLanguageTag(locale))}) else this
    fun text(id:Int)=strings.getString(id)
    manager.createNotificationChannel(NotificationChannel("hub_voice",text(R.string.voice_service_direct),NotificationManager.IMPORTANCE_LOW))
    if(!privacyAvailable(requireNotice=observed))throw SecurityException("Voice microphone permission and visible notification required")
    val open=PendingIntent.getActivity(this,830,Intent(this,MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    fun action(name:String,request:Int)=PendingIntent.getService(this,request,Intent(this,AndroidVoiceService::class.java).setAction(name).setData(Uri.parse("hub-private-voice://session/$key/$name")).putExtra("sessionKey",key),PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    val publicNotice=Notification.Builder(this,"hub_voice").setSmallIcon(android.R.drawable.stat_sys_phone_call).setContentTitle(text(R.string.voice_service_direct)).setContentText(text(R.string.voice_service_public)).setOngoing(true).build()
    val identity=Bundle().apply{putLong("hub_voice_session",key);putLong("hub_voice_generation",generation)}
    val notice=Notification.Builder(this,"hub_voice").setSmallIcon(android.R.drawable.stat_sys_phone_call)
      .setContentTitle(text(if(kind=="direct")R.string.voice_service_direct else R.string.voice_service_space))
      .setContentText(text(if(idle)R.string.voice_service_idle_muted else if(muted)R.string.voice_service_muted else if(capture)R.string.voice_service_active else R.string.voice_service_reconnecting))
      .addExtras(identity).setPublicVersion(publicNotice).setCategory(Notification.CATEGORY_CALL).setVisibility(Notification.VISIBILITY_PRIVATE).setOnlyAlertOnce(true).setOngoing(true).setContentIntent(open)
      .addAction(Notification.Action.Builder(null,text(if(muted)R.string.voice_service_unmute else R.string.voice_service_mute),action("mute",831)).build())
      .addAction(Notification.Action.Builder(null,text(R.string.voice_service_end),action("end",832)).build()).build()
    if(Build.VERSION.SDK_INT>=30) startForeground(830,notice,ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE or ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
    else if(Build.VERSION.SDK_INT>=29) startForeground(830,notice,ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK) else startForeground(830,notice)
    requested=true
  }
  /**
   * H5: a service started with startForegroundService must call startForeground before it stops,
   * or Android ends the app. A failed start posts a bare notice under the playback type, which
   * needs no runtime permission, and is removed with the service at once.
   */
  private fun satisfyForeground(){
    if(requested)return
    try{
      val manager=getSystemService(NotificationManager::class.java)
      manager.createNotificationChannel(NotificationChannel("hub_voice",getString(R.string.voice_service_direct),NotificationManager.IMPORTANCE_LOW))
      val bare=Notification.Builder(this,"hub_voice").setSmallIcon(android.R.drawable.stat_sys_phone_call).setContentTitle(getString(R.string.voice_service_direct)).build()
      if(Build.VERSION.SDK_INT>=29)startForeground(830,bare,ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK) else startForeground(830,bare)
      requested=true
    }catch(_:Exception){}
  }
  override fun onTaskRemoved(rootIntent:Intent?) { endCurrent() }
  override fun onDestroy() { destroyed=true;generation+=1;cancelStartup();handler.removeCallbacks(privacyWatchdog);if(!ending&&key>0)AndroidAudioPlugin.action(key,0);AndroidAudioPlugin.serviceStopped(key);stopForeground(STOP_FOREGROUND_REMOVE);super.onDestroy() }
}
