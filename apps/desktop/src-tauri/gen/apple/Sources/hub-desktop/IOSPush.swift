import UIKit
import UserNotifications
import PushKit
import CallKit

@_silgen_name("hub_ios_push_reply") private func rustPushReply(_ id: UInt64, _ status: Int32)
@_silgen_name("hub_ios_push_event") private func rustPushEvent(_ payload: UnsafePointer<CChar>, _ id: UInt64)

@_cdecl("hub_ios_push_boot")
public func iosPushBoot() {
  // Register before UIApplicationMain so a cold VoIP launch installs its provider immediately.
  IOSPush.shared.observeLaunch()
}
@_cdecl("hub_ios_push_request")
public func iosPushRequest(_ action: Int32, _ id: UInt64) {
  DispatchQueue.main.async { IOSPush.shared.request(action, id: id) }
}
@_cdecl("hub_ios_push_deliver")
public func iosPushDeliver(_ id: UInt64, _ raw: UnsafePointer<CChar>) {
  let data = Data(String(cString: raw).utf8)
  DispatchQueue.main.async { IOSPush.shared.deliver(id, data: data) }
}

private final class PushAppDelegate: NSObject, UIApplicationDelegate {
  let original: UIApplicationDelegate
  init(_ original: UIApplicationDelegate) { self.original = original }
  override func responds(to selector: Selector!) -> Bool {
    super.responds(to: selector) || original.responds(to: selector)
  }
  override func forwardingTarget(for selector: Selector!) -> Any? { original }
  func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
    IOSPush.shared.alertToken(token)
    original.application?(application, didRegisterForRemoteNotificationsWithDeviceToken: token)
  }
  func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: Error) {
    IOSPush.shared.registrationFailed()
    original.application?(application, didFailToRegisterForRemoteNotificationsWithError: error)
  }
}

final class IOSPush: NSObject, PKPushRegistryDelegate, UNUserNotificationCenterDelegate, CXProviderDelegate {
  static let shared = IOSPush()
  private var launch: NSObjectProtocol?
  private var appDelegate: PushAppDelegate?
  private var previousNotifications: UNUserNotificationCenterDelegate?
  private var registry: PKPushRegistry?
  private var provider: CXProvider?
  private var enabled = false
  private var alert: Data?
  private var voip: Data?
  private var enabling: UInt64?
  private var next: UInt64 = 1
  private var replies: [UInt64: ([String: Any]) -> Void] = [:]
  private var calls: [UUID: String] = [:]

  func observeLaunch() {
    launch = NotificationCenter.default.addObserver(forName: UIApplication.didFinishLaunchingNotification,
      object: nil, queue: .main) { [weak self] _ in self?.install() }
  }
  private func install() {
    guard provider == nil else { return }
    if let original = UIApplication.shared.delegate {
      let proxy = PushAppDelegate(original)
      appDelegate = proxy
      UIApplication.shared.delegate = proxy
    }
    let center = UNUserNotificationCenter.current()
    previousNotifications = center.delegate
    center.delegate = self
    let configuration = CXProviderConfiguration()
    configuration.maximumCallGroups = 1
    configuration.maximumCallsPerCallGroup = 1
    configuration.supportsVideo = false
    configuration.includesCallsInRecents = false
    configuration.supportedHandleTypes = [.generic]
    provider = CXProvider(configuration: configuration)
    provider?.setDelegate(self, queue: .main)
    // The persisted bit is only the last native registration, never the user's preference.
    // Rust reconciles privacy mode and explicit choice when its state is ready.
    enabled = UserDefaults.standard.bool(forKey: "yappers.nativePushRegistered")
    if enabled { startRegistry(); UIApplication.shared.registerForRemoteNotifications() }
  }
  func request(_ action: Int32, id: UInt64) {
    install()
    if action == 0 {
      enabled = false
      if let old = enabling { enabling = nil; rustPushReply(old, 2) }
      UserDefaults.standard.set(false, forKey: "yappers.nativePushRegistered")
      UIApplication.shared.unregisterForRemoteNotifications()
      registry?.desiredPushTypes = []; registry = nil
      alert = nil; voip = nil
      rustPushReply(id, 0)
      return
    }
    enabling = id
    UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge]) { [weak self] allowed, _ in
      DispatchQueue.main.async {
        guard let self, self.enabling == id else { return }
        guard allowed else { self.finishEnable(1); return }
        self.enabled = true
        UIApplication.shared.registerForRemoteNotifications()
        // Start PushKit after APNs has verified that the signed app has its entitlement.
      }
    }
    DispatchQueue.main.asyncAfter(deadline: .now() + 30) { [weak self] in
      guard self?.enabling == id else { return }
      self?.registrationFailed()
    }
  }
  private func finishEnable(_ status: Int32) {
    guard let id = enabling else { return }
    enabling = nil
    rustPushReply(id, status)
  }
  func registrationFailed() {
    enabled = false
    UserDefaults.standard.set(false, forKey: "yappers.nativePushRegistered")
    registry?.desiredPushTypes = []; registry = nil
    alert = nil; voip = nil
    finishEnable(2)
  }
  private func startRegistry() {
    guard registry == nil else { return }
    let registry = PKPushRegistry(queue: .main)
    registry.delegate = self
    self.registry = registry
    registry.desiredPushTypes = [.voIP]
  }
  func alertToken(_ token: Data) {
    guard enabled else { return }
    alert = token; startRegistry(); publishTokens()
  }
  func pushRegistry(_ registry: PKPushRegistry, didUpdate credentials: PKPushCredentials, for type: PKPushType) {
    guard enabled, registry === self.registry, type == .voIP else { return }
    voip = credentials.token; publishTokens()
  }
  func pushRegistry(_ registry: PKPushRegistry, didInvalidatePushTokenFor type: PKPushType) {
    guard registry === self.registry else { return }
    voip = nil
    // PushKit supplies a new token through didUpdate; never publish a stale pair.
  }
  private func publishTokens() {
    guard enabled, let alert, let voip else { return }
    #if DEBUG
    let environment = 2
    #else
    let environment = 1
    #endif
    send(["kind": "tokens", "environment": environment, "alert": Array(alert), "voip": Array(voip)])
    UserDefaults.standard.set(true, forKey: "yappers.nativePushRegistered")
    finishEnable(0)
  }
  private func send(_ payload: [String: Any], seconds: Double = 0, reply: (([String: Any]) -> Void)? = nil) {
    guard let data = try? JSONSerialization.data(withJSONObject: payload), let json = String(data: data, encoding: .utf8) else { return }
    var id: UInt64 = 0
    if let reply {
      guard replies.count < 32 else { reply([:]); return }
      id = next; next &+= 1; replies[id] = reply
      let pending = id
      DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { [weak self] in self?.replies.removeValue(forKey: pending)?([:]) }
    }
    json.withCString { rustPushEvent($0, id) }
  }
  func deliver(_ id: UInt64, data: Data) {
    let value = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
    replies.removeValue(forKey: id)?(value)
  }
  func pushRegistry(_ registry: PKPushRegistry, didReceiveIncomingPushWith payload: PKPushPayload,
    for type: PKPushType, completion: @escaping () -> Void) {
    let uuid = UUID()
    let update = CXCallUpdate()
    update.localizedCallerName = "Yappers"
    update.remoteHandle = CXHandle(type: .generic, value: "Yappers")
    update.supportsHolding = false; update.supportsGrouping = false; update.supportsUngrouping = false
    // Required on every push, before any async wake, even if disabled or duplicated.
    provider?.reportNewIncomingCall(with: uuid, update: update) { [weak self] error in
      completion()
      if error != nil { self?.calls.removeValue(forKey: uuid) }
    }
    send(["kind": "wake", "class": 2], seconds: 25) { [weak self] value in
      guard let self else { return }
      guard self.enabled, let call = value["incomingCall"] as? [String: Any], let id = call["callId"] as? String,
        !self.calls.values.contains(id) else {
        self.provider?.reportCall(with: uuid, endedAt: Date(), reason: .remoteEnded); return
      }
      self.calls[uuid] = id
      // Identity remains generic until the local privacy-aware caller lookup is connected.
    }
  }
  func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
    withCompletionHandler completion: @escaping (UNNotificationPresentationOptions) -> Void) {
    if notification.request.trigger is UNPushNotificationTrigger {
      completion([])
      send(["kind": "wake", "class": 1], seconds: 10) { _ in }
    } else if let delegate = previousNotifications,
      delegate.responds(to: #selector(userNotificationCenter(_:willPresent:withCompletionHandler:))) {
      delegate.userNotificationCenter?(center, willPresent: notification, withCompletionHandler: completion)
    } else { completion([.banner, .sound]) }
  }
  func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
    withCompletionHandler completion: @escaping () -> Void) {
    if let delegate = previousNotifications,
      delegate.responds(to: #selector(userNotificationCenter(_:didReceive:withCompletionHandler:))) {
      delegate.userNotificationCenter?(center, didReceive: response, withCompletionHandler: completion)
    } else { completion() }
  }
  func providerDidReset(_ provider: CXProvider) { calls.removeAll() }
  func provider(_ provider: CXProvider, perform action: CXAnswerCallAction) {
    // Step 7 supplies the owned call action and audio activation. Never expose the WebView.
    action.fail()
    provider.reportCall(with: action.callUUID, endedAt: Date(), reason: .failed)
    calls.removeValue(forKey: action.callUUID)
  }
  func provider(_ provider: CXProvider, perform action: CXEndCallAction) {
    calls.removeValue(forKey: action.callUUID); action.fulfill()
  }
}
