package io.yappers.app

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Handler
import android.os.Looper
import android.os.Build
import android.content.Intent
import android.app.NotificationManager
import java.lang.ref.WeakReference
import android.media.AudioDeviceInfo
import app.tauri.annotation.InvokeArg
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import androidx.appcompat.app.AppCompatActivity
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import app.tauri.annotation.Command
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.PermissionState
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

/** Permission and focus only. Capture/playback PCM never crosses the WebView or plugin RPC. */
@InvokeArg internal class AudioAcquireArgs { var kind: String = "space"; var sessionKey: Long = 0; var muted:Boolean=false }
@InvokeArg internal class AudioStreamArgs { var id: Long = 0; var sessionKey:Long=0; var inputDeviceId: Int? = null; var outputDeviceId: Int? = null }
@InvokeArg internal class AudioRouteArgs { var speaker: Boolean? = null; var expectedSessionKey: Long? = null }
@InvokeArg internal class AudioMutedArgs { var sessionKey: Long=0; var muted:Boolean=false; var idle:Boolean=false;var sequence:Long=0 }
@TauriPlugin(permissions = [Permission(strings = [Manifest.permission.RECORD_AUDIO], alias = "microphone"), Permission(strings = [Manifest.permission.BLUETOOTH_CONNECT], alias = "bluetooth"),Permission(strings=[Manifest.permission.POST_NOTIFICATIONS],alias="callNotifications")])
class AndroidAudioPlugin(private val activity: Activity) : Plugin(activity) {
  companion object {
    @Volatile private var current: WeakReference<AndroidAudioPlugin>?=null
    fun serviceStarted(key:Long){current?.get()?.let{owner->owner.activity.runOnUiThread{owner.serviceReady(key,true)}}}
    fun serviceFailed(key:Long){current?.get()?.let{owner->owner.activity.runOnUiThread{owner.serviceReady(key,false)}}}
    fun serviceStopped(key:Long){current?.get()?.let{owner->owner.activity.runOnUiThread{if(key==owner.sessionKey){owner.serviceActive=false;owner.serviceOwned=false;owner.publish()}}}}
    fun action(key:Long,action:Int){current?.get()?.let{owner->owner.activity.runOnUiThread{owner.callAction(key,action)}}}
    /** The lock-screen call screen's speaker switch, for the call it answered. */
    fun speakerFromLockedCall(on:Boolean){current?.get()?.let{owner->owner.activity.runOnUiThread{if(owner.allowed()&&owner.focused&&owner.leases>0)owner.routing.setSpeaker(on){}}}}
  }
  private val audio = activity.applicationContext.getSystemService(Context.AUDIO_SERVICE) as AudioManager
  private val host = activity as LifecycleOwner
  @Volatile private var foreground = host.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
  @Volatile private var focused = false
  @Volatile private var leases = 0
  private var prompted = false
  private var permissionPending = false
  private var permissionInvoke: Invoke? = null
  private var grantedInvoke: Invoke? = null
  private var previousMode = AudioManager.MODE_NORMAL
  private var modeOwned = false
  private var focusRequested = false
  @Volatile private var destroyed = false
  @Volatile private var serviceActive=false
  private var serviceOwned=false
  @Volatile private var muted=false
  private var idleMuted=false
  private var muteSequence=0L
  private var notificationPrompted=false
  private var serviceInvoke:Invoke?=null
  @Volatile private var endingSession=false
  private val streams = ConcurrentHashMap<Long, AndroidVoiceEngine>()
  private val ioWorker = Executors.newSingleThreadExecutor()
  private val routing = AndroidAudioRouting(audio)
  @Volatile private var sessionKey = 0L
  private var kind = "space"
  private var bluetoothPrompted = false
  private val initialized = nativeInitialize(activity.applicationContext)
  private val focusListener = AudioManager.OnAudioFocusChangeListener { change ->
    focused = change == AudioManager.AUDIOFOCUS_GAIN && leases > 0 &&
      allowed() && !destroyed && focusRequested && modeOwned
    publish()
  }
  private val request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
    .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
    .setAcceptsDelayedFocusGain(false)
    .setOnAudioFocusChangeListener(focusListener, Handler(Looper.getMainLooper()))
    .build()

  // Tauri's generated process observer is not registered by this host. Capture follows this
  // Activity directly, including QR/system activities, without changing other plugins.
  private val observer = object : DefaultLifecycleObserver {
    override fun onResume(owner: LifecycleOwner) { resumeHost() }
    override fun onPause(owner: LifecycleOwner) { pauseHost() }
    override fun onStop(owner: LifecycleOwner) { stopHost() }
    override fun onDestroy(owner: LifecycleOwner) { destroyHost() }
  }
  init { current=WeakReference(this);activity.runOnUiThread { if (!destroyed) host.lifecycle.addObserver(observer) } }

  private external fun nativeInitialize(context: Context): Boolean
  private external fun nativeState(foreground: Boolean, focused: Boolean, permitted: Boolean)
  private external fun nativeAction(key:Long,action:Int)

  private fun permitted() = activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
  /** In front: the app, its call service, or the lock-screen call screen holding an answered call. */
  private fun allowed()=foreground || serviceActive || LockedCallActivity.holdsAnsweredCall()
  private fun publish() { if (initialized) nativeState(allowed(), focused, permitted()) }
  private fun result(invoke: Invoke, status: String) = invoke.resolve(JSObject().apply { put("status", status) })

  @Command fun acquire(invoke: Invoke) = activity.runOnUiThread {
    if (!initialized) { result(invoke, "audio_failed"); return@runOnUiThread }
    if (!allowed() || destroyed || activity.isFinishing || activity.isDestroyed) { result(invoke, "device_unavailable"); return@runOnUiThread }
    val scope=invoke.parseArgs(AudioAcquireArgs::class.java)
    if((leases>0 || serviceOwned) && scope.sessionKey!=sessionKey){result(invoke,"device_busy");return@runOnUiThread}
    if(scope.kind !in listOf("space","direct","microphone_test") || scope.sessionKey<=0){result(invoke,"audio_failed");return@runOnUiThread}
    if(scope.sessionKey!=sessionKey){idleMuted=false;endingSession=false};muted=scope.muted
    sessionKey=scope.sessionKey;kind=scope.kind
    if (!permitted()) {
      if (permissionPending) { result(invoke, "device_busy"); return@runOnUiThread }
      // A denied permission never produces repeated dialogs from the automatic device keeper.
      if (prompted || getPermissionState("microphone") == PermissionState.DENIED) { publish(); result(invoke, "permission_denied"); return@runOnUiThread }
      prompted = true
      permissionPending = true
      permissionInvoke = invoke
      requestPermissionForAlias("microphone", invoke, "microphoneResult")
    } else checkBluetooth(invoke)
  }

  @PermissionCallback private fun microphoneResult(invoke: Invoke) {
    if (permissionInvoke !== invoke) return // A stopped/destroyed host already settled this request.
    permissionInvoke = null
    permissionPending = false
    if (permitted() && !destroyed) {
      if (foreground) checkBluetooth(invoke) else grantedInvoke = invoke
    }
    else { publish(); result(invoke, "permission_denied") }
  }

  private fun needsBluetooth():Boolean {
    if(Build.VERSION.SDK_INT<31||activity.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT)==PackageManager.PERMISSION_GRANTED)return false
    return try{audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS).any{it.type==AudioDeviceInfo.TYPE_BLUETOOTH_SCO||it.type==AudioDeviceInfo.TYPE_BLE_HEADSET||it.type==AudioDeviceInfo.TYPE_BLUETOOTH_A2DP}}catch(_:SecurityException){false}
  }
  private fun checkBluetooth(invoke: Invoke) {
    if (needsBluetooth() && !bluetoothPrompted) {
      bluetoothPrompted = true; permissionPending = true; permissionInvoke = invoke
      requestPermissionForAlias("bluetooth", invoke, "bluetoothResult")
    } else checkNotifications(invoke)
  }
  @PermissionCallback private fun bluetoothResult(invoke: Invoke) {
    if (permissionInvoke !== invoke) return
    permissionInvoke = null; permissionPending = false
    if (foreground) checkNotifications(invoke) else grantedInvoke = invoke
  }
  private fun checkNotifications(invoke:Invoke){
    if(kind!="microphone_test"&&Build.VERSION.SDK_INT>=33&&!notificationPrompted&&activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)!=PackageManager.PERMISSION_GRANTED){notificationPrompted=true;permissionPending=true;permissionInvoke=invoke;requestPermissionForAlias("callNotifications",invoke,"notificationResult")}
    else openFocus(invoke)
  }
  @PermissionCallback private fun notificationResult(invoke:Invoke){if(permissionInvoke!==invoke)return;permissionInvoke=null;permissionPending=false;if(foreground)openFocus(invoke)else grantedInvoke=invoke}

  private fun openFocus(invoke: Invoke) {
    if (!allowed() || activity.isFinishing || activity.isDestroyed) { publish(); result(invoke, "device_unavailable"); return }
    try {
      val args = invoke.parseArgs(AudioAcquireArgs::class.java)
      if (args.kind !in listOf("space", "direct", "microphone_test") || args.sessionKey <= 0) { result(invoke, "audio_failed"); return }
      if (leases == 0) {
        previousMode = audio.mode
        audio.mode = AudioManager.MODE_IN_COMMUNICATION
        modeOwned = true
        focused = audio.requestAudioFocus(request) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
        focusRequested = focused
        if (!focused) { releaseFocus(); result(invoke, "device_busy"); return }
      }
      if (!focused) { publish(); result(invoke, "device_busy"); return }
      sessionKey = args.sessionKey; kind = args.kind
      routing.begin(sessionKey, kind)
      if(kind!="microphone_test" && !serviceActive){
        if(!(foreground || LockedCallActivity.holdsAnsweredCall()) || serviceInvoke!=null){releaseFocus();result(invoke,"device_unavailable");return}
        // H5: with notifications off the service cannot show its notice; refuse before starting it.
        if(!AndroidVoiceService.noticeAllowed(activity)){releaseFocus();publish();result(invoke,"permission_denied");return}
        serviceInvoke=invoke
        activity.startForegroundService(Intent(activity,AndroidVoiceService::class.java).putExtra("sessionKey",sessionKey).putExtra("kind",kind).putExtra("muted",muted))
        serviceOwned=true
      } else {leases+=1;publish();result(invoke,"granted")}
    } catch (_: SecurityException) { serviceInvoke=null;if (leases == 0) releaseFocus(); publish(); result(invoke, "permission_denied") }
      catch (_: Exception) { serviceInvoke=null;if (leases == 0) releaseFocus(); publish(); result(invoke, "audio_failed") }
  }

  @Command fun release(invoke: Invoke) = activity.runOnUiThread {
    val args=invoke.parseArgs(AudioMutedArgs::class.java)
    if(args.sessionKey!=sessionKey){invoke.resolve(JSObject());return@runOnUiThread}
    leases = (leases - 1).coerceAtLeast(0)
    if (leases == 0) releaseFocus()
    invoke.resolve(JSObject())
  }
  private fun serviceReady(key:Long,ready:Boolean){
    if(key!=sessionKey)return
    val pending=serviceInvoke;serviceInvoke=null
    if(!ready || destroyed || endingSession){serviceActive=false;releaseFocus();if(pending!=null)result(pending,"audio_failed");return}
    serviceActive=true
    if(pending!=null){leases+=1;publish();result(pending,"granted")}
  }
  private fun stopService(key:Long){if(serviceOwned)AndroidVoiceService.stopIfCurrent(key);serviceActive=false;serviceOwned=false}
  private fun callAction(key:Long,action:Int){
    if(key!=sessionKey||key<=0)return
    if(action==0){endingSession=true;val pending=serviceInvoke;serviceInvoke=null;if(pending!=null)result(pending,"device_unavailable");stopService(key);releaseFocus();runIo{streams.values.forEach{it.requestStop()}}}
    nativeAction(key,action)
  }
  @Command fun sessionEnded(invoke: Invoke) = activity.runOnUiThread {
    val args = invoke.parseArgs(AudioMutedArgs::class.java)
    if (args.sessionKey == sessionKey) {
      endingSession = true
      stopService(sessionKey)
      releaseFocus()
    }
    invoke.resolve(JSObject())
  }
  @Command fun callMuted(invoke:Invoke)=activity.runOnUiThread{
    val args=invoke.parseArgs(AudioMutedArgs::class.java)
    if(args.sessionKey!=sessionKey||args.sequence<=muteSequence){invoke.resolve(JSObject());return@runOnUiThread}
    muteSequence=args.sequence
    muted=args.muted;idleMuted=muted&&(idleMuted||args.idle)
    val requested=!muted && allowed() && focused && permitted()
    runIo(invoke){
      if(args.sessionKey!=sessionKey){invoke.resolve(JSObject());return@runIo}
      try{streams.values.forEach{it.setCapture(requested)}}catch(_:Throwable){streams.values.forEach{it.requestStop()}}
      activity.runOnUiThread{
        if(args.sessionKey==sessionKey)refreshNotification()
        invoke.resolve(JSObject())
      }
    }
  }

  private fun refreshNotification(){
    if(serviceActive&&!endingSession)AndroidVoiceService.updateIfCurrent(sessionKey,muted,idleMuted,streams.values.any{it.isCapturing})
  }

  private fun releaseFocus() {
    focused = false
    publish()
    routing.stop()
    if (focusRequested) {
      focusRequested = false
      try { audio.abandonAudioFocusRequest(request) } catch (_: Exception) { }
    }
    if (modeOwned) {
      modeOwned = false
      try { audio.mode = previousMode } catch (_: Exception) { }
    }
  }

  private fun resumeHost() {
    if (destroyed) return
    foreground = host.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
    publish()
    if (foreground) {
      val pending = grantedInvoke
      grantedInvoke = null
      if (pending != null) checkBluetooth(pending) // Completes only the explicit permission request.
    }
  }

  private fun pauseHost() { foreground = false;if(!serviceActive){releaseFocus();runIo{streams.values.forEach { it.requestStop() }}}else publish() }
  private fun stopHost() { pauseHost();cancelPermissionRequest();if(!serviceActive&&kind!="microphone_test"&&sessionKey>0)callAction(sessionKey,0) }
  private fun cancelPermissionRequest() {
    val pending = grantedInvoke ?: permissionInvoke
    grantedInvoke = null
    permissionInvoke = null
    permissionPending = false
    if (pending != null) result(pending, "device_unavailable")
  }
  private fun destroyHost() {
    if (destroyed) return
    destroyed = true
    if(kind!="microphone_test"&&sessionKey>0){callAction(sessionKey,0);stopService(sessionKey)}
    stopHost()
    host.lifecycle.removeObserver(observer)
    routing.close()
    ioWorker.execute { streams.values.forEach { it.close() }; streams.clear() }
    ioWorker.shutdown()
  }

  private fun runIo(operation:()->Unit){
    try {ioWorker.execute{operation()}}catch(_:java.util.concurrent.RejectedExecutionException){}
  }
  private fun runIo(invoke:Invoke, operation:()->Unit){
    try {ioWorker.execute{operation()}}catch(_:java.util.concurrent.RejectedExecutionException){result(invoke,"device_unavailable")}
  }

  @Command fun createStreams(invoke: Invoke) {
    val args = invoke.parseArgs(AudioStreamArgs::class.java)
    runIo(invoke) {
      try {
        if (args.sessionKey!=sessionKey || endingSession || !allowed() || !focused || !permitted() || destroyed) { result(invoke, "device_unavailable"); return@runIo }
        if (args.id <= 0 || streams.size >= 2 || streams.containsKey(args.id)) { result(invoke, "device_busy"); return@runIo }
        streams[args.id] = AndroidVoiceEngine(args.id, audio, args.inputDeviceId, args.outputDeviceId)
        result(invoke, "granted")
      } catch (_: SecurityException) { result(invoke, "permission_denied") }
        catch (_: Exception) { result(invoke, "audio_failed") }
    }
  }
  @Command fun startStreams(invoke: Invoke) {
    val args = invoke.parseArgs(AudioStreamArgs::class.java)
    runIo(invoke) { try {
      if (args.sessionKey!=sessionKey || endingSession || !allowed() || !focused || !permitted() || destroyed) { result(invoke, "device_unavailable"); return@runIo }
      val engine = streams[args.id] ?: run { result(invoke, "device_unavailable"); return@runIo }
      engine.start(!muted); activity.runOnUiThread{if(args.sessionKey==sessionKey)refreshNotification()}; result(invoke, "granted")
    } catch (_: SecurityException) { result(invoke, "permission_denied") } catch (_: Exception) { result(invoke, "audio_failed") } }
  }
  @Command fun stopStreams(invoke: Invoke) {
    val args = invoke.parseArgs(AudioStreamArgs::class.java)
    runIo(invoke) { streams.remove(args.id)?.close(); activity.runOnUiThread{if(args.sessionKey==sessionKey)refreshNotification()}; result(invoke, "granted") }
  }
  @Command fun route(invoke: Invoke) = activity.runOnUiThread {
    val args = invoke.parseArgs(AudioRouteArgs::class.java)
    val engine = streams.values.firstOrNull { it.isRunning }
    val active = allowed() && focused && leases > 0 && engine != null
    val stale = args.speaker != null && (!active || args.expectedSessionKey != sessionKey)
    // A switch answers once the system routed it (#9), so the reply names the new device.
    if (!stale && args.speaker != null) routing.setSpeaker(args.speaker!!) { resolveRoute(invoke, false) }
    else resolveRoute(invoke, stale)
  }
  private fun resolveRoute(invoke: Invoke, stale: Boolean) {
    val engine = streams.values.firstOrNull { it.isRunning }
    val active = allowed() && focused && leases > 0 && engine != null
    val device = if (active) routing.device(engine?.outputDevice()) else null
    invoke.resolve(JSObject().apply {
      put("supported", true); put("active", active); put("sessionKey", if (active) sessionKey else null)
      put("route", device); put("speaker", device == "speaker")
      put("aecAvailable", engine?.aecAvailable); put("aecEnabled", engine?.aecEnabled)
      put("bluetoothPermissionNeeded", needsBluetooth()); put("error", if (stale) "stale_session" else null)
      val manager=activity.getSystemService(NotificationManager::class.java)
      put("muted",muted);put("idleMuted",idleMuted);put("serviceActive",serviceActive)
      put("captureActive",engine?.isCapturing==true);put("notificationVisible",serviceActive&&manager.areNotificationsEnabled()&&manager.getNotificationChannel("hub_voice")?.importance!=NotificationManager.IMPORTANCE_NONE)
    })
  }
  override fun onResume() { resumeHost() }
  override fun onPause() { pauseHost() }
  override fun onStop() { stopHost() }
  override fun onDestroy(activity: AppCompatActivity) { destroyHost() }
}
