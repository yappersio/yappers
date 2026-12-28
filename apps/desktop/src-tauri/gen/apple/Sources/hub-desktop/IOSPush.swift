import UIKit
import UserNotifications
import PushKit
import CallKit
import LocalAuthentication
import AVFAudio

@_silgen_name("hub_ios_push_reply") private func rustPushReply(_ id: UInt64, _ status: Int32)
@_silgen_name("hub_ios_push_event") private func rustPushEvent(_ payload: UnsafePointer<CChar>, _ id: UInt64)
@_silgen_name("yappers_callkit_audio_active") private func callkitAudioActive(_ active: Bool)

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
@_cdecl("hub_ios_clear_notifications")
public func iosClearNotifications() {
  DispatchQueue.main.async {
    let center = UNUserNotificationCenter.current()
    center.removeAllDeliveredNotifications()
    center.removeAllPendingNotificationRequests()
    IOSPush.shared.forgetRoutedTags()
  }
}

/// A read here or on a sibling device (decision 2026-11-21): the conversation's delivered
/// notices go. A notice's thread is the target the page posted it with; `tag` names the
/// conversation as Android's engine tags it (`direct:<peer>`, `channel:<space>/<channel>`). An
/// account switch clears every notice, so the delivered ones are the account's own.
@_cdecl("hub_ios_dismiss_conversation")
public func iosDismissConversation(_ tag: UnsafePointer<CChar>) {
  let tag = String(cString: tag)
  DispatchQueue.main.async {
    let center = UNUserNotificationCenter.current()
    center.getDeliveredNotifications { delivered in
      let read = delivered.filter { conversationTag(note: $0) == tag }.map { $0.request.identifier }
      if !read.isEmpty { center.removeDeliveredNotifications(withIdentifiers: read) }
    }
  }
}

/// The conversation a delivered notice's thread names, tagged as `hub_ios_dismiss_conversation`
/// expects; nil for a notice that names none.
private func conversationTag(note: UNNotification) -> String? {
  guard let data = note.request.content.threadIdentifier.data(using: .utf8),
    let target = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return nil }
  switch target["kind"] as? String {
  case "direct": return (target["peerAccountId"] as? String).map { "direct:\($0)" }
  case "channel":
    guard let space = target["spaceId"] as? String, let channel = target["channelId"] as? String else { return nil }
    return "channel:\(space)/\(channel)"
  default: return nil
  }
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
    IOSPush.shared.registrationFailed(error)
    original.application?(application, didFailToRegisterForRemoteNotificationsWithError: error)
  }
  func application(_ application: UIApplication, didReceiveRemoteNotification userInfo: [AnyHashable: Any],
    fetchCompletionHandler completion: @escaping (UIBackgroundFetchResult) -> Void) {
    DispatchQueue.main.async {
      // The foreground MESSAGE path, including its ten-second reply deadline.
      var wake: [String: Any] = ["kind": "wake", "class": 1]
      if let tag = IOSPush.routeTag(userInfo) { wake["tag"] = tag }
      IOSPush.shared.send(wake, seconds: 10) { value in
        IOSPush.shared.remember(routed: value, tag: wake["tag"] as? String)
        guard let timedOut = value["timedOut"] as? Bool, !timedOut else { completion(.failed); return }
        completion((value["fetchedItems"] as? Int ?? 0) > 0 ? .newData : .noData)
      }
    }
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
  private var waiting: [UUID: CXAnswerCallAction] = [:]
  private var videoCalls = Set<UUID>()
  private var authentication: [UUID: LAContext] = [:]
  private var activating: [UUID: (authorized: Bool, video: Bool)] = [:]
  private var answered = Set<UUID>()
  private var pendingEnds = Set<UUID>()
  /// The call that rings here now, as Rust last told; nil without one.
  private var ringing: String?
  /// The longest an answered placeholder lives without its live ring, from the push.
  private static let answeredPlaceholderWait: TimeInterval = 30
  /// M3: route tags whose wake belonged to another account, with that account's slot. Their
  /// system alerts are never taken for the active account's, and a tap opens their own slot.
  private var routedSlots: [String: String] = [:]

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
    configuration.supportsVideo = true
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
        // This deadline starts after the permission decision. A slow token is a retryable timeout
        // (3), not a missing capability: registration stays on, so a late token publishes. Rust's
        // own 35 s wait covers the whole request, prompt included, and also ends as a retry.
        DispatchQueue.main.asyncAfter(deadline: .now() + 30) { [weak self] in
          guard self?.enabling == id else { return }
          self?.finishEnable(3)
        }
      }
    }
  }
  private func finishEnable(_ status: Int32) {
    guard let id = enabling else { return }
    enabling = nil
    rustPushReply(id, status)
  }
  func registrationFailed(_ error: Error) {
    enabled = false
    UserDefaults.standard.set(false, forKey: "yappers.nativePushRegistered")
    registry?.desiredPushTypes = []; registry = nil
    alert = nil; voip = nil
    let failure = error as NSError
    if failure.domain == UNErrorDomain && failure.code == UNError.Code.notificationsNotAllowed.rawValue {
      finishEnable(1)
    } else if failure.domain == NSCocoaErrorDomain && (failure.code == 3000 || failure.code == 3010) {
      // Missing aps-environment entitlement, or remote notifications unsupported.
      finishEnable(4)
    } else {
      finishEnable(2)
    }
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
  fileprivate func send(_ payload: [String: Any], seconds: Double = 0, reply: (([String: Any]) -> Void)? = nil) {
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
  /// The gateway's optional per-wake tag: a 16-byte nonce and an 8-byte tag, 48 lowercase hex.
  static func routeTag(_ info: [AnyHashable: Any]) -> String? {
    guard let tag = info["t"] as? String, tag.count == 48,
      tag.allSatisfy({ $0.isHexDigit && !$0.isUppercase }) else { return nil }
    return tag
  }
  private static func isSlotLike(_ value: String) -> Bool {
    value.count == 16 && value.allSatisfy({ $0.isHexDigit && !$0.isUppercase })
  }
  /// Records a routed wake's tag and slot from Rust's answer (M3). Main queue only.
  fileprivate func remember(routed value: [String: Any], tag: String?) {
    guard value["routed"] as? Bool == true, let tag, let slot = value["slot"] as? String,
      Self.isSlotLike(slot) else { return }
    if routedSlots.count >= 64 { routedSlots.removeAll() }
    routedSlots[tag] = slot
  }
  /// The slot a system alert belongs to when its tag was routed to another account. Main queue only.
  func routedSlot(_ info: [AnyHashable: Any]) -> String? {
    Self.routeTag(info).flatMap { routedSlots[$0] }
  }
  /// The tags routed to other accounts, for a filter that runs off the main queue.
  func routedTags() -> Set<String> { Set(routedSlots.keys) }
  /// A swap drops every notice; the next account's wakes route afresh.
  func forgetRoutedTags() { routedSlots.removeAll() }
  /// A routed wake for an inactive account: never opens or unlocks it. Only the local
  /// label is shown; an unnamed slot gets generic text. The slot rides with the notice so
  /// a tap can switch to exactly that account.
  private func routedNotice(_ label: String, slot: String?, call: Bool, completion: @escaping () -> Void) {
    let content = UNMutableNotificationContent()
    if call {
      content.title = label.isEmpty
        ? NSLocalizedString("WAKE_GENERIC_CALL", comment: "")
        : String(format: NSLocalizedString("WAKE_CALL", comment: ""), label)
    } else {
      content.title = label.isEmpty
        ? NSLocalizedString("WAKE_MESSAGE", comment: "")
        : String(format: NSLocalizedString("WAKE_ACTIVITY", comment: ""), label)
    }
    content.body = ""
    if let slot, slot.count == 16, slot.allSatisfy({ $0.isHexDigit && !$0.isUppercase }) {
      content.userInfo = ["routedSlot": slot]
    }
    UNUserNotificationCenter.current().add(
      UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil)) { _ in completion() }
  }
  func deliver(_ id: UInt64, data: Data) {
    let value = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
    if id == 0 { install(); callChanged(value); return }
    replies.removeValue(forKey: id)?(value)
  }
  func pushRegistry(_ registry: PKPushRegistry, didReceiveIncomingPushWith payload: PKPushPayload,
    for type: PKPushType, completion: @escaping () -> Void) {
    let uuid = UUID()
    let pushedAt = Date()
    let update = CXCallUpdate()
    update.localizedCallerName = "Yappers"
    update.remoteHandle = CXHandle(type: .generic, value: "Yappers")
    update.supportsHolding = false; update.supportsGrouping = false; update.supportsUngrouping = false
    // The live ring came before its push and shows already: on the open app's own screen, or as
    // the CallKit call it made.
    let shown = ringing.map { id in
      UIApplication.shared.applicationState == .active || calls.values.contains(id)
    } ?? false
    // Required on every push, before any async wake, even if disabled or duplicated.
    provider?.reportNewIncomingCall(with: uuid, update: update) { [weak self] error in
      completion()
      DispatchQueue.main.async {
        guard let self else { return }
        if error != nil { self.remove(uuid) } else if shown { self.end(uuid, reason: .remoteEnded) }
      }
    }
    calls[uuid] = ""
    var wake: [String: Any] = ["kind": "wake", "class": 2]
    if let tag = Self.routeTag(payload.dictionaryPayload) { wake["tag"] = tag }
    send(wake, seconds: 25) { [weak self] value in
      guard let self else { return }
      self.remember(routed: value, tag: wake["tag"] as? String)
      // Another account's call has its notice even when the placeholder ended early.
      if value["routed"] as? Bool == true {
        if self.calls[uuid] != nil { self.end(uuid, reason: .remoteEnded) }
        self.routedNotice(value["label"] as? String ?? "", slot: value["slot"] as? String, call: true) {}
        return
      }
      guard self.calls[uuid] == "" else { return }
      // The call ended before it rang here: end the placeholder now, not after its wait.
      if value["answeredElsewhere"] as? Bool == true {
        self.end(uuid, reason: .answeredElsewhere)
        return
      }
      if value["cancelled"] as? Bool == true {
        self.end(uuid, reason: .remoteEnded)
        return
      }
      let call = value["incomingCall"] as? [String: Any]
      let id = call?["callId"] as? String
      if self.enabled, let id,
        !self.calls.contains(where: { $0.key != uuid && $0.value == id }),
        !self.ringsOnScreen(uuid) {
        self.calls[uuid] = id
        if self.pendingEnds.contains(uuid) {
          self.callAction("end", uuid: uuid) { _, _ in }; self.remove(uuid); return
        }
        // Accept on the generic PushKit placeholder did not disclose video.
        if let action = self.waiting.removeValue(forKey: uuid) { self.answer(action, video: false) }
        return
      }
      // No usable ring from this wake. An answer waiting on the placeholder lives until the
      // ring comes or 30 s after the push, within CallKit's action timeout; callChanged
      // answers the waiting action when the ring appears.
      if id == nil, self.waiting[uuid] != nil, self.calls[uuid] == "", !self.pendingEnds.contains(uuid) {
        let wait = max(0, pushedAt.addingTimeInterval(IOSPush.answeredPlaceholderWait).timeIntervalSinceNow)
        DispatchQueue.main.asyncAfter(deadline: .now() + wait) { [weak self] in
          guard let self, self.calls[uuid] == "", self.waiting[uuid] != nil else { return }
          self.end(uuid, reason: .remoteEnded)
        }
        return
      }
      self.end(uuid, reason: .remoteEnded)
    }
  }
  func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
    withCompletionHandler completion: @escaping (UNNotificationPresentationOptions) -> Void) {
    if notification.request.trigger is UNPushNotificationTrigger {
      completion([])
      var wake: [String: Any] = ["kind": "wake", "class": 1]
      if let tag = Self.routeTag(notification.request.content.userInfo) { wake["tag"] = tag }
      DispatchQueue.main.async { self.send(wake, seconds: 10) { [weak self] value in
        self?.remember(routed: value, tag: wake["tag"] as? String)
        if value["routed"] as? Bool == true {
          self?.routedNotice(value["label"] as? String ?? "", slot: value["slot"] as? String, call: false) {}
        }
      } }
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
  /// Whether the open app rings on its own screen, so the placeholder `uuid` would be a second
  /// ring; not once the person answered or declined the placeholder.
  private func ringsOnScreen(_ uuid: UUID) -> Bool {
    UIApplication.shared.applicationState == .active && waiting[uuid] == nil && !pendingEnds.contains(uuid)
  }
  private func callChanged(_ state: [String: Any]) {
    if state["answeredElsewhere"] as? Bool == true || state["cancelled"] as? Bool == true {
      let reason: CXCallEndedReason = state["answeredElsewhere"] as? Bool == true
        ? .answeredElsewhere : .remoteEnded
      for (uuid, id) in calls where id.isEmpty { end(uuid, reason: reason) }
      return
    }
    let id = state["callId"] as? String
    ringing = state["ringing"] as? Bool == true ? id : nil
    for (uuid, existing) in calls where !existing.isEmpty && existing != id { end(uuid, reason: .remoteEnded) }
    guard let id else { return }
    var uuid = calls.first(where: { $0.value == id })?.key
    if uuid == nil, state["ringing"] as? Bool == true {
      uuid = calls.first(where: { $0.value.isEmpty })?.key
      if let uuid, ringsOnScreen(uuid) { end(uuid, reason: .remoteEnded); return }
      if let uuid { calls[uuid] = id }
      else if UIApplication.shared.applicationState != .active {
        let fresh = UUID()
        let update = callUpdate(state)
        calls[fresh] = id; uuid = fresh
        provider?.reportNewIncomingCall(with: fresh, update: update) { [weak self] error in
          if error != nil { DispatchQueue.main.async { self?.remove(fresh) } }
        }
      }
    }
    guard let uuid else { return }
    if pendingEnds.contains(uuid) {
      callAction("end", uuid: uuid) { _, _ in }; remove(uuid); return
    }
    provider?.reportCall(with: uuid, updated: callUpdate(state))
    if state["video"] as? Bool == true { videoCalls.insert(uuid) }
    else { videoCalls.remove(uuid) }
    if let action = waiting.removeValue(forKey: uuid) { answer(action, video: false) }
    if state["ringing"] as? Bool == false && !answered.contains(uuid) {
      end(uuid, reason: .answeredElsewhere)
    }
  }
  private func callUpdate(_ state: [String: Any]) -> CXCallUpdate {
    let update = CXCallUpdate()
    update.hasVideo = state["video"] as? Bool == true
    update.localizedCallerName = state["caller"] as? String ?? "Yappers"
    update.remoteHandle = CXHandle(type: .generic, value: "Yappers")
    update.supportsHolding = false; update.supportsGrouping = false; update.supportsUngrouping = false
    return update
  }
  private func remove(_ uuid: UUID) {
    videoCalls.remove(uuid)
    calls.removeValue(forKey: uuid)
    waiting.removeValue(forKey: uuid)?.fail()
    authentication.removeValue(forKey: uuid)?.invalidate()
    activating.removeValue(forKey: uuid)
    answered.remove(uuid)
    pendingEnds.remove(uuid)
  }
  private func end(_ uuid: UUID, reason: CXCallEndedReason) {
    if reason == .failed { callAction("end", uuid: uuid) { _, _ in } }
    provider?.reportCall(with: uuid, endedAt: Date(), reason: reason)
    remove(uuid)
  }
  private func callAction(_ action: String, uuid: UUID, extra: [String: Any] = [:], reply: @escaping (Bool, [String: Any]) -> Void) {
    guard let id = calls[uuid], !id.isEmpty else { reply(false, [:]); return }
    var payload = extra
    if payload["video"] == nil { payload["video"] = videoCalls.contains(uuid) }
    payload["kind"] = "call"; payload["action"] = action; payload["callId"] = id
    send(payload, seconds: 10) { value in reply(value["ok"] as? Bool == true, value) }
  }
  func providerDidReset(_ provider: CXProvider) {
    callkitAudioActive(false)
    for uuid in Array(calls.keys) { callAction("end", uuid: uuid) { _, _ in }; remove(uuid) }
  }
  func provider(_ provider: CXProvider, perform action: CXAnswerCallAction) {
    guard let id = calls[action.callUUID] else { action.fail(); return }
    if id.isEmpty { waiting[action.callUUID] = action; return }
    answer(action, video: videoCalls.contains(action.callUUID))
  }
  private func answer(_ action: CXAnswerCallAction, video: Bool) {
    let uuid = action.callUUID
    callAction("prepare", uuid: uuid) { [weak self] ok, result in
      guard let self, !action.isComplete, self.calls[uuid] != nil else { return }
      guard ok else { action.fail(); self.end(uuid, reason: .failed); return }
      let prepare: (Bool) -> Void = { [weak self] authorized in
        guard let self, !action.isComplete, self.calls[uuid] != nil else { return }
        do {
          try AVAudioSession.sharedInstance().setCategory(.playAndRecord, mode: .voiceChat, options: [.allowBluetoothHFP])
          self.answered.insert(uuid)
          self.activating[uuid] = (authorized, video)
          action.fulfill()
          // CallKit owns session activation. Rust's device open starts only in didActivate.
          DispatchQueue.main.asyncAfter(deadline: .now() + 10) { [weak self] in
            guard self?.activating[uuid] != nil else { return }
            self?.end(uuid, reason: .failed)
          }
        } catch { action.fail(); self.end(uuid, reason: .failed) }
      }
      if result["requiresUnlock"] as? Bool != true { prepare(false); return }
      let context = LAContext()
      self.authentication[uuid] = context
      // This proves the phone owner for a call, and never unlocks the app or vault.
      context.evaluatePolicy(.deviceOwnerAuthentication,
        localizedReason: NSLocalizedString("CALL_UNLOCK_REASON", comment: "")) { [weak self] success, _ in
        DispatchQueue.main.async {
          self?.authentication.removeValue(forKey: uuid)?.invalidate()
          if success { prepare(true) } else { action.fail() }
        }
      }
    }
  }
  func provider(_ provider: CXProvider, didActivate audioSession: AVAudioSession) {
    callkitAudioActive(true)
    let pending = activating
    activating.removeAll()
    for (uuid, consent) in pending {
      callAction("accept", uuid: uuid, extra: ["authorized": consent.authorized,
        "video": consent.video]) { [weak self] ok, _ in
        if !ok { self?.end(uuid, reason: .failed) }
      }
    }
  }
  func provider(_ provider: CXProvider, didDeactivate audioSession: AVAudioSession) {
    callkitAudioActive(false)
  }
  func provider(_ provider: CXProvider, timedOutPerforming action: CXAction) {
    action.fail()
    if let call = action as? CXCallAction { end(call.callUUID, reason: .failed) }
  }
  func provider(_ provider: CXProvider, perform action: CXEndCallAction) {
    if calls[action.callUUID] == "" {
      pendingEnds.insert(action.callUUID)
      waiting.removeValue(forKey: action.callUUID)?.fail()
      action.fulfill()
      return
    }
    callAction("end", uuid: action.callUUID) { [weak self] ok, _ in
      if ok { action.fulfill() } else { action.fail() }
      self?.remove(action.callUUID)
    }
  }
  func provider(_ provider: CXProvider, perform action: CXSetMutedCallAction) {
    callAction("mute", uuid: action.callUUID, extra: ["muted": action.isMuted]) { ok, _ in
      if ok { action.fulfill() } else { action.fail() }
    }
  }
}
