import AVFoundation
import Darwin
import ImageIO
import PhotosUI
import UIKit
import UniformTypeIdentifiers
import UserNotifications
import WebKit

@_silgen_name("hub_ios_web_content_terminated")
private func hubIOSWebContentTerminated(_ attempt: UInt32)

// The Rust setup installs this on Tauri's own WKWebView. No second webview or IPC origin exists.
@_cdecl("hub_ios_native_install")
func hubIOSNativeInstall(_ rawView: UnsafeMutableRawPointer?, _ cachePath: UnsafePointer<CChar>?) {
  guard let rawView, let cachePath else { return }
  let view = Unmanaged<WKWebView>.fromOpaque(rawView).takeUnretainedValue()
  let path = String(cString: cachePath)
  if Thread.isMainThread { IOSNativeBridge.install(on: view, cachePath: path) }
  else { DispatchQueue.main.async { IOSNativeBridge.install(on: view, cachePath: path) } }
}

@_cdecl("hub_ios_native_open_url")
func hubIOSNativeOpenURL(_ rawURL: UnsafePointer<CChar>?) {
  guard let rawURL else { return }
  let url = String(cString: rawURL)
  DispatchQueue.main.async { IOSNativeBridge.enqueueOpenURL(url) }
}

private final class IOSNativeBridge: NSObject, WKScriptMessageHandler, UNUserNotificationCenterDelegate {
  static var current: IOSNativeBridge?
  private static var earlyOpenURLs: [String] = []
  private weak var webView: WKWebView?
  private let files: IOSFileEngine
  private let qr = IOSQrScanner()
  private let photos = IOSPhotoPicker()
  private var navigation: IOSNavigationRecovery?
  private var notificationContext: [String: Any] = [:]
  private var openURLs: [String] = []
  private var openOverflow = false
  // Persisted: a tap after iOS ended the process still finds its conversation.
  private var receipts: [[String: Any]] = IOSNativeBridge.storedReceipts()
  private var pendingClicks: [[String: Any]] = []
  /** A routed notice's slot, kept until the page can switch to it (a cold start). */
  private var pendingRoutedSlot: String?

  static func install(on view: WKWebView, cachePath: String) {
    view.scrollView.contentInsetAdjustmentBehavior = .never
    // App cards and timelines own scrolling; the outer WebView must stay at the screen origin.
    view.scrollView.isScrollEnabled = false
    view.scrollView.bounces = false
    if current?.webView === view { return }
    let bridge = IOSNativeBridge(view: view, cachePath: cachePath)
    current = bridge
    bridge.navigation = IOSNavigationRecovery(forwarding: view.navigationDelegate)
    view.navigationDelegate = bridge.navigation
    let controller = view.configuration.userContentController
    controller.add(bridge, name: "hubNative")
    #if DEBUG
    let devOrigin = " || (pageURL.protocol === 'http:' && pageURL.hostname === 'localhost' && pageURL.port === '1420')"
    #else
    let devOrigin = ""
    #endif
    let source = """
      (() => {
        const pageURL = new URL(location.href);
        if (pageURL.username !== '' || pageURL.password !== '' ||
            !((pageURL.protocol === 'tauri:' && pageURL.hostname === 'localhost' && pageURL.port === '')\(devOrigin))) return;
        if (window.HubNative) return;
        const native = { onmessage: null, postMessage(message) {
          window.webkit.messageHandlers.hubNative.postMessage(message);
        }};
        Object.defineProperty(window, 'HubNative', { value: native, configurable: false });
      })();
      """
    controller.addUserScript(WKUserScript(source: source, injectionTime: .atDocumentStart, forMainFrameOnly: true))
    view.evaluateJavaScript(source)
    UNUserNotificationCenter.current().delegate = bridge
    for url in earlyOpenURLs { bridge.acceptOpenURL(url) }
    earlyOpenURLs.removeAll()
  }

  private static let receiptsKey = "yappers.notificationReceipts"

  // The unexpired receipts of notifications shown by this or an earlier run.
  private static func storedReceipts() -> [[String: Any]] {
    let now = Date().timeIntervalSince1970
    let stored = UserDefaults.standard.array(forKey: receiptsKey) as? [[String: Any]] ?? []
    return stored.suffix(128).filter { ($0["expires"] as? TimeInterval ?? 0) > now }.map { receipt -> [String: Any] in
      var restored = receipt
      if !(restored["target"] is String) { restored["target"] = NSNull() }
      return restored
    }
  }

  // Only property-list values are stored: a target is kept when it is a string.
  private func persistReceipts() {
    let stored = receipts.map { receipt -> [String: Any] in
      var entry = receipt.filter { $0.key != "target" }
      if let target = receipt["target"] as? String { entry["target"] = target }
      return entry
    }
    UserDefaults.standard.set(stored, forKey: Self.receiptsKey)
  }

  static func enqueueOpenURL(_ url: String) {
    if let current { current.acceptOpenURL(url) }
    else if earlyOpenURLs.count < 8 { earlyOpenURLs.append(url) }
  }

  private init(view: WKWebView, cachePath: String) {
    webView = view
    files = IOSFileEngine(cachePath: cachePath)
    super.init()
  }

  func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
    let origin = message.frameInfo.securityOrigin
    guard message.frameInfo.isMainFrame,
      let frameURL = message.frameInfo.request.url, let currentURL = webView?.url,
      frameURL == currentURL, Self.trusted(frameURL, origin: origin),
      let source = message.body as? String, source.utf8.count <= 16_384,
      let data = source.data(using: .utf8),
      let request = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
      let id = request["id"] as? String, (1...96).contains(id.count),
      let method = request["method"] as? String else { return }
    let args = request["args"] as? [String: Any] ?? [:]
    let reply: ([String: Any]) -> Void = { [weak self] result in self?.reply(id: id, result: result, from: frameURL) }
    switch method {
    case "takeOpenUrls":
      var urls = openURLs
      openURLs.removeAll()
      if openOverflow { urls.append("yappers://invalid"); openOverflow = false }
      reply(Self.ok(urls))
    case "files.save", "files.export", "files.open", "files.view", "files.discard": files.handle(method, args: args, reply: reply)
    case "photos.pick": photos.pick(reply: reply)
    case "qr.scan", "qr.cancel": qr.handle(method, args: args, reply: reply)
    case let value where value.hasPrefix("notifications."): handleNotification(value, args: args, reply: reply)
    case "app.settings": Self.openSettings(); reply(Self.ok([String: Any]()))
    case "microphone.status": reply(Self.ok(Self.microphoneStatus()))
    case "microphone.permission":
      // Asks while undetermined; once decided it answers at once with the standing grant.
      AVAudioSession.sharedInstance().requestRecordPermission { _ in
        DispatchQueue.main.async { reply(Self.ok(Self.microphoneStatus())) }
      }
    default: reply(Self.failure("ios_native_unavailable"))
    }
  }

  private static func microphoneStatus() -> [String: Any] {
    let permission = AVAudioSession.sharedInstance().recordPermission
    return ["permissionGranted": permission == .granted, "canRequest": permission == .undetermined]
  }

  // This app's page in Settings, where its notifications and microphone are both granted.
  private static func openSettings() {
    if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
  }

  private static func trusted(_ url: URL, origin: WKSecurityOrigin) -> Bool {
    guard url.user == nil, url.password == nil,
      origin.protocol == url.scheme, origin.host == url.host,
      origin.port == (url.port ?? 0) else { return false }
    if url.scheme == "tauri" && url.host == "localhost" && url.port == nil { return true }
    #if DEBUG
    if url.scheme == "http" && url.host == "localhost" && url.port == 1420 { return true }
    #endif
    return false
  }

  private func reply(id: String, result: [String: Any], from frameURL: URL) {
    guard webView?.url == frameURL else { return }
    var value = result
    value["id"] = id
    guard JSONSerialization.isValidJSONObject(value),
      let data = try? JSONSerialization.data(withJSONObject: value),
      let json = String(data: data, encoding: .utf8),
      let literalData = try? JSONSerialization.data(withJSONObject: json, options: [.fragmentsAllowed]),
      let literal = String(data: literalData, encoding: .utf8) else { return }
    webView?.evaluateJavaScript("window.HubNative?.onmessage?.({data: \(literal)})")
  }

  func acceptOpenURL(_ raw: String) {
    guard raw.utf8.count <= 9_000, let url = URL(string: raw),
      let scheme = url.scheme?.lowercased() else { return }
    // An iOS Universal Link arrives as the page's https URL; the web layer reads
    // its fragment and turns it into the same open intent as yappers://.
    let webLink = scheme == "https" && url.host?.lowercased() == "yapp.contact"
    guard scheme == "yappers" || scheme == "yapjoin1" || webLink else { return }
    let queryValue = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-._~"))
    let normalized = scheme == "yapjoin1"
      ? "yappers://spaces/join?link=" + (raw.addingPercentEncoding(withAllowedCharacters: queryValue) ?? "")
      : raw
    if openURLs.count >= 8 { openOverflow = true } else { openURLs.append(normalized) }
    webView?.evaluateJavaScript("window.dispatchEvent(new Event('hub:open-url'))")
  }

  private func handleNotification(_ method: String, args: [String: Any], reply: @escaping ([String: Any]) -> Void) {
    let center = UNUserNotificationCenter.current()
    switch method {
    case "notifications.status": notificationStatus(reply)
    case "notifications.permission":
      center.requestAuthorization(options: [.alert, .badge, .sound]) { _, _ in
        DispatchQueue.main.async { self.notificationStatus(reply) }
      }
    case "notifications.context":
      let prior = notificationContext["accountId"] as? String
      let account = args["accountId"] as? String
      if prior != account || args["enabled"] as? Bool != true || args["doNotDisturb"] as? Bool == true
        || args["resetQueued"] as? Bool == true
        || (args["locked"] as? Bool == true && notificationContext["locked"] as? Bool != true) {
        clearNotifications()
      }
      notificationContext = args
      notificationStatus(reply)
    case "notifications.show": showNotification(args, reply: reply)
    case "notifications.takeClicks":
      let account = notificationContext["accountId"] as? String
      let unlocked = notificationContext["locked"] as? Bool == false
      let now = Date().timeIntervalSince1970
      // A tap on the generic push alert names no account: it opens this account's newest arrival.
      let clicks: [[String: Any]] = unlocked ? pendingClicks.compactMap { click in
        if click["newest"] as? Bool == true {
          return (click["expires"] as? TimeInterval ?? 0) > now ? ["accountId": account ?? "", "newest": true] : nil
        }
        return click["accountId"] as? String == account ? click : nil
      } : []
      if unlocked { pendingClicks.removeAll() }
      reply(Self.ok(clicks))
    case "notifications.takeRoutedSlot":
      let slot = pendingRoutedSlot ?? ""
      pendingRoutedSlot = nil
      reply(Self.ok(["slot": slot]))
    case "notifications.settings": Self.openSettings(); reply(Self.ok([String: Any]()))
    case "notifications.clear": clearNotifications(); reply(Self.ok([String: Any]()))
    default: reply(Self.failure("ios_native_unavailable"))
    }
  }

  private func notificationStatus(_ reply: @escaping ([String: Any]) -> Void) {
    UNUserNotificationCenter.current().getNotificationSettings { settings in
      let granted = settings.authorizationStatus == .authorized || settings.authorizationStatus == .provisional
      let enabled = granted && settings.alertSetting == .enabled
      DispatchQueue.main.async {
        reply(Self.ok(["permissionGranted": granted, "enabled": enabled,
          "audibleChannelEnabled": enabled && settings.soundSetting == .enabled,
          "silentChannelEnabled": enabled, "canRequest": settings.authorizationStatus == .notDetermined]))
      }
    }
  }

  private func showNotification(_ args: [String: Any], reply: @escaping ([String: Any]) -> Void) {
    guard let account = notificationContext["accountId"] as? String,
      account == args["accountId"] as? String,
      notificationContext["sessionId"] as? String == args["sessionId"] as? String,
      notificationContext["enabled"] as? Bool == true,
      notificationContext["doNotDisturb"] as? Bool != true else {
      reply(Self.ok(["shown": false])); return
    }
    let locked = notificationContext["locked"] as? Bool != false
    let genericTitle = bounded(notificationContext["genericTitle"] as? String ?? "Yappers", 120)
    let genericBody = bounded(notificationContext["genericBody"] as? String ?? "", 240)
    let content = UNMutableNotificationContent()
    content.title = locked ? genericTitle : bounded(args["title"] as? String ?? genericTitle, 120)
    content.body = locked ? genericBody : (notificationContext["showContent"] as? Bool == true
      ? bounded(args["body"] as? String ?? "", 240)
      : bounded(notificationContext["hiddenBody"] as? String ?? genericBody, 240))
    // The user's Sounds choice holds everywhere (M4); in the background the app plays no
    // sound of its own, so a quiet notice there still takes the system one.
    if notificationContext["sounds"] as? Bool == true
      && (UIApplication.shared.applicationState != .active || args["quiet"] as? Bool != true) {
      content.sound = .default
    }
    if let conversation = args["target"] as? String { content.threadIdentifier = conversation }
    let token = UUID().uuidString
    content.userInfo = ["hubReceipt": token]
    receipts.append(["token": token, "accountId": account, "target": args["target"] ?? NSNull(),
      "expires": Date().addingTimeInterval(24 * 3600).timeIntervalSince1970])
    if receipts.count > 128 { receipts.removeFirst(receipts.count - 128) }
    persistReceipts()
    centerAdd(content, token: token) { success in
      if success { Self.removeDeliveredWakeAlerts() }
      reply(Self.ok(["shown": success]))
    }
  }

  // The real notice replaces the generic push alert that woke the app: one notice per message.
  // Another account's alert stays (M3): its tag was routed away from the active account.
  private static func removeDeliveredWakeAlerts() {
    let center = UNUserNotificationCenter.current()
    let routed = IOSPush.shared.routedTags()
    center.getDeliveredNotifications { delivered in
      let wakes = delivered.filter { note in
        note.request.content.threadIdentifier == "wake"
          && !(IOSPush.routeTag(note.request.content.userInfo).map { routed.contains($0) } ?? false)
      }.map { $0.request.identifier }
      if !wakes.isEmpty { center.removeDeliveredNotifications(withIdentifiers: wakes) }
    }
  }

  private func centerAdd(_ content: UNMutableNotificationContent, token: String, done: @escaping (Bool) -> Void) {
    UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: token, content: content, trigger: nil)) { error in
      DispatchQueue.main.async { done(error == nil) }
    }
  }

  private func clearNotifications() {
    let ids = receipts.compactMap { $0["token"] as? String }
    UNUserNotificationCenter.current().removePendingNotificationRequests(withIdentifiers: ids)
    UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: ids)
    receipts.removeAll()
    persistReceipts()
  }

  func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
    withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
    completionHandler(notification.request.content.sound == nil ? [.banner] : [.banner, .sound])
  }

  func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
    withCompletionHandler completionHandler: @escaping () -> Void) {
    DispatchQueue.main.async {
      defer { completionHandler() }
      let userInfo = response.notification.request.content.userInfo
      // A routed notice for an inactive slot, or the system alert of a wake routed to one
      // (M3): its tap switches to exactly that slot.
      let routedSlot = userInfo["routedSlot"] as? String
        ?? (userInfo["hubReceipt"] == nil ? IOSPush.shared.routedSlot(userInfo) : nil)
      if let slot = routedSlot,
        slot.count == 16, slot.allSatisfy({ $0.isHexDigit && !$0.isUppercase }) {
        // The page takes the slot on mount, so a cold tap is not lost; a mounted page
        // hears the event and takes it from the same place.
        self.pendingRoutedSlot = slot
        self.webView?.evaluateJavaScript(
          "window.dispatchEvent(new CustomEvent('hub:notification-click',{detail:{slot:'\(slot)'}}))")
        return
      }
      if userInfo["hubReceipt"] == nil && userInfo["w"] != nil {
        self.pendingClicks.append(["newest": true, "expires": Date().timeIntervalSince1970 + 600])
        self.pendingClicks = Array(self.pendingClicks.suffix(8))
        self.webView?.evaluateJavaScript("window.dispatchEvent(new Event('hub:notification-click'))")
        return
      }
      guard let token = userInfo["hubReceipt"] as? String,
        let index = self.receipts.firstIndex(where: { $0["token"] as? String == token }) else { return }
      let receipt = self.receipts.remove(at: index)
      self.persistReceipts()
      if (receipt["expires"] as? TimeInterval ?? 0) > Date().timeIntervalSince1970 {
        self.pendingClicks.append(receipt)
        self.pendingClicks = Array(self.pendingClicks.suffix(8))
        self.webView?.evaluateJavaScript("window.dispatchEvent(new Event('hub:notification-click'))")
      }
    }
  }

  private func bounded(_ text: String, _ limit: Int) -> String {
    String(text.map { character in
      if character.isNewline { return " " }
      if let ascii = character.asciiValue, ascii < 32 { return " " }
      return String(character)
    }.joined().prefix(limit))
  }

  static func ok(_ value: Any) -> [String: Any] { ["ok": true, "value": value] }
  static func failure(_ code: String) -> [String: Any] { ["ok": false, "error": code] }
}

// Preserve Tauri's navigation policy, downloads and IPC initialization callbacks.
private final class IOSNavigationRecovery: NSObject, WKNavigationDelegate {
  private let original: WKNavigationDelegate?
  private var attempts = 0

  init(forwarding original: WKNavigationDelegate?) {
    self.original = original
    super.init()
  }

  override func responds(to selector: Selector!) -> Bool {
    super.responds(to: selector) || (original?.responds(to: selector) ?? false)
  }

  override func forwardingTarget(for selector: Selector!) -> Any? {
    original?.responds(to: selector) == true ? original : super.forwardingTarget(for: selector)
  }

  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
    attempts += 1
    NSLog("Yappers WebContent terminated; recovery attempt %d", attempts)
    hubIOSWebContentTerminated(UInt32(clamping: attempts))
    // The native Rust session survives. Reload only the page, never restart the app.
    if attempts <= 3 {
      DispatchQueue.main.asyncAfter(deadline: .now() + Double(1 << (attempts - 1))) { [weak webView] in
        webView?.reload()
      }
    } else if let host = topController() {
      let alert = UIAlertController(title: "Yappers",
        message: NSLocalizedString("SCREEN_STOPPED_MESSAGE", comment: ""), preferredStyle: .alert)
      alert.addAction(UIAlertAction(title: NSLocalizedString("RELOAD", comment: ""), style: .default) { [weak self, weak webView] _ in
        self?.attempts = 0
        webView?.reload()
      })
      host.present(alert, animated: true)
    }
  }
}

private final class IOSPhotoPicker: NSObject, PHPickerViewControllerDelegate {
  private var reply: (([String: Any]) -> Void)?
  private var operation: UUID?
  private var progress: Progress?
  private var observation: NSKeyValueObservation?
  private var loading: UIAlertController?

  func pick(reply: @escaping ([String: Any]) -> Void) {
    guard self.reply == nil, let host = topController() else {
      reply(IOSNativeBridge.failure("mobile_files_busy")); return
    }
    self.reply = reply
    operation = UUID()
    var configuration = PHPickerConfiguration()
    configuration.filter = .images
    configuration.selectionLimit = 1
    configuration.preferredAssetRepresentationMode = .current
    let picker = PHPickerViewController(configuration: configuration)
    picker.delegate = self
    host.present(picker, animated: true)
  }

  func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
    picker.dismiss(animated: true) { [self] in
      guard let provider = results.first?.itemProvider, let id = operation else {
        finish(IOSNativeBridge.ok(["jpeg": NSNull()])); return
      }
      guard let host = topController() else {
        finish(IOSNativeBridge.failure("mobile_photo_failed")); return
      }
      let alert = UIAlertController(title: NSLocalizedString("OPENING_PHOTO", comment: ""),
        message: "0%", preferredStyle: .alert)
      alert.addAction(UIAlertAction(title: NSLocalizedString("CANCEL_ACTION", comment: ""), style: .cancel) { [weak self] _ in
        self?.progress?.cancel()
        self?.finish(IOSNativeBridge.ok(["jpeg": NSNull()]))
      })
      loading = alert
      host.present(alert, animated: true)
      // Consume the temporary representation before this callback returns. ImageIO decodes
      // only the bounded working image, even for a full-resolution HEIC from iCloud.
      let transfer = provider.loadFileRepresentation(forTypeIdentifier: UTType.image.identifier) { [weak self] url, error in
        let jpeg: Data? = autoreleasepool {
          guard error == nil, let url,
            let source = CGImageSourceCreateWithURL(url as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary),
            let thumbnail = CGImageSourceCreateThumbnailAtIndex(source, 0, [
              kCGImageSourceCreateThumbnailFromImageAlways: true,
              kCGImageSourceCreateThumbnailWithTransform: true,
              kCGImageSourceThumbnailMaxPixelSize: 2048,
              kCGImageSourceShouldCacheImmediately: true
            ] as CFDictionary) else { return nil }
          return UIImage(cgImage: thumbnail).jpegData(compressionQuality: 0.9)
        }
        DispatchQueue.main.async {
          guard let self, self.operation == id else { return }
          guard let jpeg, jpeg.count <= 4 * 1024 * 1024 else {
            self.finish(IOSNativeBridge.failure("mobile_photo_failed")); return
          }
          self.finish(IOSNativeBridge.ok(["jpeg": jpeg.base64EncodedString()]))
        }
      }
      progress = transfer
      observation = transfer.observe(\.fractionCompleted, options: [.initial, .new]) { [weak self] progress, _ in
        let percent = Int(progress.fractionCompleted * 100)
        DispatchQueue.main.async {
          guard self?.operation == id else { return }
          self?.loading?.message = "\(percent)%"
        }
      }
    }
  }

  private func finish(_ result: [String: Any]) {
    let callback = reply
    reply = nil; operation = nil; observation = nil; progress = nil
    let alert = loading
    loading = nil
    if let alert, alert.presentingViewController != nil {
      alert.dismiss(animated: true) { callback?(result) }
    } else { callback?(result) }
  }
}

private final class IOSFileEngine: NSObject, UIDocumentPickerDelegate {
  private let root: URL
  private let rootPath: String
  private let imports: URL
  private var documentReply: (([String: Any]) -> Void)?
  private var exportFile: URL?
  private var requests = Set<String>()
  private var sharing = false
  private var activeFolders = Set<String>()
  private var sweepFolders: FileManager.DirectoryEnumerator?
  init(cachePath: String) {
    try? FileManager.default.createDirectory(at: URL(fileURLWithPath: cachePath), withIntermediateDirectories: true)
    rootPath = (Self.canonical(cachePath) ?? cachePath) + "/mobile-exports"
    root = URL(fileURLWithPath: rootPath)
    imports = URL(fileURLWithPath: cachePath).appendingPathComponent("mobile-imports")
    super.init()
    sweepOldFiles()
    sweepImports()
  }

  func handle(_ method: String, args: [String: Any], reply: @escaping ([String: Any]) -> Void) {
    if method == "files.save" || method == "files.export" || method == "files.view" {
      let requestedFolder = (args["path"] as? String).flatMap { checked($0) }
        .flatMap { Self.canonical($0.path) }.map { ($0 as NSString).deletingLastPathComponent }
      sweepOldFiles(protecting: requestedFolder)
    }
    switch method {
    case "files.open":
      guard !sharing, let host = topController() else { reply(IOSNativeBridge.failure("mobile_files_busy")); return }
      sharing = true
      documentReply = reply
      let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.data], asCopy: false)
      picker.allowsMultipleSelection = false
      picker.delegate = self
      host.present(picker, animated: true)
    case "files.save", "files.export":
      if args["prepareOnly"] as? Bool == true {
        let token = UUID().uuidString
        requests.insert(token)
        reply(IOSNativeBridge.ok(["destination": NSNull(), "requestId": token]))
      } else {
        guard let token = args["requestId"] as? String, requests.remove(token) != nil,
          let path = args["path"] as? String, let file = checked(path),
          let folderPath = Self.canonical(file.path), !sharing,
          let host = topController() else { reply(IOSNativeBridge.failure("mobile_file_invalid")); return }
        let folder = (folderPath as NSString).deletingLastPathComponent
        guard !activeFolders.contains(folder) else {
          reply(IOSNativeBridge.failure("mobile_files_busy")); return
        }
        sharing = true
        activeFolders.insert(folder)
        if method == "files.export" {
          exportFile = file
          documentReply = reply
          let picker = UIDocumentPickerViewController(forExporting: [file], asCopy: true)
          picker.delegate = self
          host.present(picker, animated: true)
          return
        }
        let sheet = UIActivityViewController(activityItems: [file], applicationActivities: nil)
        sheet.completionWithItemsHandler = { [weak self] _, completed, _, error in
          self?.sharing = false
          self?.activeFolders.remove(folder)
          try? FileManager.default.removeItem(at: file.deletingLastPathComponent())
          reply(error == nil ? IOSNativeBridge.ok(["destination": completed ? "share-sheet" as Any : NSNull()])
            : IOSNativeBridge.failure("mobile_file_save_failed"))
        }
        if let popover = sheet.popoverPresentationController {
          popover.sourceView = host.view
          popover.sourceRect = CGRect(x: host.view.bounds.midX, y: host.view.bounds.midY, width: 1, height: 1)
        }
        host.present(sheet, animated: true)
      }
    case "files.view":
      guard let path = args["path"] as? String, let file = checked(path),
        let folderPath = Self.canonical(file.path),
        let host = topController() else { reply(IOSNativeBridge.failure("mobile_file_invalid")); return }
      let folder = (folderPath as NSString).deletingLastPathComponent
      guard !activeFolders.contains(folder) else { reply(IOSNativeBridge.failure("mobile_files_busy")); return }
      activeFolders.insert(folder)
      let sheet = UIActivityViewController(activityItems: [file], applicationActivities: nil)
      sheet.completionWithItemsHandler = { [weak self] _, _, _, _ in
        self?.activeFolders.remove(folder)
        try? FileManager.default.removeItem(at: file.deletingLastPathComponent())
      }
      if let popover = sheet.popoverPresentationController {
        popover.sourceView = host.view
        popover.sourceRect = CGRect(x: host.view.bounds.midX, y: host.view.bounds.midY, width: 1, height: 1)
      }
      host.present(sheet, animated: true)
      reply(IOSNativeBridge.ok(["destination": "share-sheet"]))
    case "files.discard":
      if let token = args["requestId"] as? String { requests.remove(token) }
      if let path = args["path"] as? String, let file = checked(path) {
        let folder = Self.canonical(file.path).map { ($0 as NSString).deletingLastPathComponent }
        if let folder, !activeFolders.contains(folder) {
          try? FileManager.default.removeItem(at: file.deletingLastPathComponent())
        }
      }
      reply(IOSNativeBridge.ok(["destination": NSNull()]))
    default: reply(IOSNativeBridge.failure("ios_native_unavailable"))
    }
  }

  func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
    finishDocument(IOSNativeBridge.ok([exportFile == nil ? "path" : "destination": NSNull()]))
  }

  func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
    guard let url = urls.first else { documentPickerWasCancelled(controller); return }
    if exportFile != nil {
      finishDocument(IOSNativeBridge.ok(["destination": url.lastPathComponent, "name": url.lastPathComponent]))
      return
    }
    let root = imports
    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      let accessed = url.startAccessingSecurityScopedResource()
      defer { if accessed { url.stopAccessingSecurityScopedResource() } }
      var coordinationError: NSError?
      var staged: URL?
      NSFileCoordinator().coordinate(readingItemAt: url, options: [], error: &coordinationError) { source in
        let folder = root.appendingPathComponent(UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased())
        do {
          let values = try source.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey, .contentModificationDateKey])
          guard values.isRegularFile == true, (values.fileSize ?? 0) <= 2 * 1024 * 1024 else { return }
          let file = try FileHandle(forReadingFrom: source)
          defer { try? file.close() }
          var data = Data()
          while data.count <= 2 * 1024 * 1024 {
            let chunk = try file.read(upToCount: min(64 * 1024, 2 * 1024 * 1024 + 1 - data.count)) ?? Data()
            if chunk.isEmpty { break }
            data.append(chunk)
          }
          guard data.count <= 2 * 1024 * 1024 else { return }
          try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700])
          let name = source.lastPathComponent.components(separatedBy: .controlCharacters).joined()
          let destination = folder.appendingPathComponent(name.isEmpty ? "backup.yabk" : name)
          try data.write(to: destination, options: [.atomic, .completeFileProtection])
          if let modified = values.contentModificationDate {
            try FileManager.default.setAttributes([.modificationDate: modified], ofItemAtPath: destination.path)
          }
          staged = destination
        } catch { try? FileManager.default.removeItem(at: folder) }
      }
      DispatchQueue.main.async {
        if let staged, coordinationError == nil {
          self?.finishDocument(IOSNativeBridge.ok(["path": staged.path]))
        } else {
          if let staged { try? FileManager.default.removeItem(at: staged.deletingLastPathComponent()) }
          self?.finishDocument(IOSNativeBridge.failure("mobile_file_open_failed"))
        }
      }
    }
  }

  private func finishDocument(_ result: [String: Any]) {
    if let file = exportFile {
      let folder = file.deletingLastPathComponent()
      if let canonical = Self.canonical(folder.path) { activeFolders.remove(canonical) }
      try? FileManager.default.removeItem(at: folder)
    }
    let callback = documentReply
    documentReply = nil; exportFile = nil; sharing = false
    callback?(result)
  }

  private func sweepImports() {
    let keys: Set<URLResourceKey> = [.isDirectoryKey, .isSymbolicLinkKey, .contentModificationDateKey]
    guard let folders = FileManager.default.enumerator(at: imports, includingPropertiesForKeys: Array(keys),
      options: [.skipsSubdirectoryDescendants]) else { return }
    for _ in 0..<128 {
      guard let folder = folders.nextObject() as? URL else { break }
      guard folder.lastPathComponent.range(of: "^[0-9a-f]{32}$", options: .regularExpression) != nil,
        let values = try? folder.resourceValues(forKeys: keys), values.isDirectory == true,
        values.isSymbolicLink != true, let date = values.contentModificationDate,
        date < Date().addingTimeInterval(-3600) else { continue }
      try? FileManager.default.removeItem(at: folder)
    }
  }

  private func checked(_ path: String) -> URL? {
    guard path.hasPrefix("/"), path.utf8.count <= 4096,
      !path.unicodeScalars.contains(where: { $0.value < 32 }),
      Self.canonical(root.path) == rootPath,
      let canonicalFile = Self.canonical(path) else { return nil }
    let supplied = URL(fileURLWithPath: path).standardizedFileURL
    let folder = (canonicalFile as NSString).deletingLastPathComponent
    guard (folder as NSString).deletingLastPathComponent == rootPath,
      (folder as NSString).lastPathComponent.range(of: "^[0-9a-f]{32}$", options: .regularExpression) != nil,
      Self.canonical(supplied.deletingLastPathComponent().path) == folder,
      let folderValues = try? supplied.deletingLastPathComponent().resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey]),
      folderValues.isDirectory == true, folderValues.isSymbolicLink != true,
      let fileValues = try? supplied.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]),
      fileValues.isRegularFile == true, fileValues.isSymbolicLink != true else { return nil }
    return supplied
  }

  private static func canonical(_ path: String) -> String? {
    path.withCString { source in
      var buffer = [CChar](repeating: 0, count: Int(PATH_MAX))
      return buffer.withUnsafeMutableBufferPointer { storage in
        guard let resolved = Darwin.realpath(source, storage.baseAddress) else { return nil }
        return String(cString: resolved)
      }
    }
  }

  private func sweepOldFiles(protecting requestedFolder: String? = nil) {
    let manager = FileManager.default
    guard Self.canonical(root.path) == rootPath else { return }
    let keys: [URLResourceKey] = [.isDirectoryKey, .isRegularFileKey, .isSymbolicLinkKey, .contentModificationDateKey]
    if sweepFolders == nil {
      sweepFolders = manager.enumerator(at: root, includingPropertiesForKeys: keys,
        options: [.skipsSubdirectoryDescendants], errorHandler: nil)
    }
    let cutoff = Date().addingTimeInterval(-60 * 60)
    let deadline = ProcessInfo.processInfo.systemUptime + 0.02
    var remaining = 128
    while remaining > 0 && ProcessInfo.processInfo.systemUptime < deadline {
      guard let folder = sweepFolders?.nextObject() as? URL else {
        sweepFolders = nil
        break
      }
      remaining -= 1
      guard let folderPath = Self.canonical(folder.path),
        (folderPath as NSString).deletingLastPathComponent == rootPath,
        (folderPath as NSString).lastPathComponent.range(of: "^[0-9a-f]{32}$", options: .regularExpression) != nil,
        folderPath != requestedFolder, !activeFolders.contains(folderPath),
        let values = try? folder.resourceValues(forKeys: Set(keys)),
        values.isDirectory == true, values.isSymbolicLink != true,
        let modified = values.contentModificationDate, modified < cutoff,
        let children = manager.enumerator(at: folder, includingPropertiesForKeys: keys,
          options: [.skipsSubdirectoryDescendants], errorHandler: nil) else { continue }
      var files: [URL] = []
      var valid = true
      while ProcessInfo.processInfo.systemUptime < deadline, let child = children.nextObject() as? URL {
        remaining -= 1
        guard remaining > 0, let checkedFile = checked(child.path),
          Self.canonical(checkedFile.path) == Self.canonical(child.path) else {
          valid = false; break
        }
        files.append(checkedFile)
      }
      if ProcessInfo.processInfo.systemUptime >= deadline { valid = false }
      if valid {
        for file in files {
          if ProcessInfo.processInfo.systemUptime >= deadline { break }
          try? manager.removeItem(at: file)
        }
        if ProcessInfo.processInfo.systemUptime < deadline {
          _ = folder.path.withCString { Darwin.rmdir($0) }
        }
      }
    }
  }
}

private final class IOSQrScanner: NSObject, AVCaptureMetadataOutputObjectsDelegate {
  private var operation: String?
  private var reply: (([String: Any]) -> Void)?
  private var session: AVCaptureSession?
  private var controller: UIViewController?

  func handle(_ method: String, args: [String: Any], reply respond: @escaping ([String: Any]) -> Void) {
    guard let id = args["operationId"] as? String,
      id.range(of: "^[A-Za-z0-9_-]{1,96}$", options: .regularExpression) != nil else {
      respond(IOSNativeBridge.failure("qr_request_invalid")); return
    }
    if method == "qr.cancel" {
      if operation == id { finish(text: nil, error: nil) }
      respond(IOSNativeBridge.ok([String: Any]())); return
    }
    guard operation == nil else { respond(IOSNativeBridge.failure("qr_busy")); return }
    operation = id; reply = respond
    switch AVCaptureDevice.authorizationStatus(for: .video) {
    case .authorized: start(args)
    case .notDetermined:
      AVCaptureDevice.requestAccess(for: .video) { granted in
        DispatchQueue.main.async { granted ? self.start(args) : self.finish(text: nil, error: "qr_permission_denied") }
      }
    default: finish(text: nil, error: "qr_permission_denied")
    }
  }

  private func start(_ args: [String: Any]) {
    guard operation != nil, let host = topController(),
      let device = AVCaptureDevice.default(for: .video),
      let input = try? AVCaptureDeviceInput(device: device) else {
      finish(text: nil, error: "qr_camera_unavailable"); return
    }
    let capture = AVCaptureSession()
    let output = AVCaptureMetadataOutput()
    guard capture.canAddInput(input), capture.canAddOutput(output) else {
      finish(text: nil, error: "qr_camera_unavailable"); return
    }
    capture.addInput(input); capture.addOutput(output)
    output.setMetadataObjectsDelegate(self, queue: .main)
    output.metadataObjectTypes = [.qr]
    let screen = UIViewController()
    screen.view.backgroundColor = .black
    screen.modalPresentationStyle = .fullScreen
    let preview = AVCaptureVideoPreviewLayer(session: capture)
    preview.videoGravity = .resizeAspectFill
    preview.frame = UIScreen.main.bounds
    screen.view.layer.addSublayer(preview)
    let close = UIButton(type: .system)
    close.setTitle(args["cancel"] as? String ?? NSLocalizedString("CANCEL_ACTION", comment: ""), for: .normal)
    close.tintColor = .white
    close.frame = CGRect(x: 24, y: 48, width: 100, height: 48)
    close.addTarget(self, action: #selector(cancel), for: .touchUpInside)
    screen.view.addSubview(close)
    session = capture; controller = screen
    host.present(screen, animated: true) { DispatchQueue.global(qos: .userInitiated).async { capture.startRunning() } }
    DispatchQueue.main.asyncAfter(deadline: .now() + 300) { [weak self] in
      if self?.session === capture { self?.finish(text: nil, error: "qr_timeout") }
    }
  }

  @objc private func cancel() { finish(text: nil, error: nil) }

  func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput metadataObjects: [AVMetadataObject], from connection: AVCaptureConnection) {
    guard let value = (metadataObjects.first as? AVMetadataMachineReadableCodeObject)?.stringValue else { return }
    finish(text: value, error: nil)
  }

  private func finish(text: String?, error: String?) {
    let callback = reply
    reply = nil; operation = nil
    let capture = session
    session = nil
    DispatchQueue.global(qos: .userInitiated).async { capture?.stopRunning() }
    controller?.dismiss(animated: true)
    controller = nil
    callback?(IOSNativeBridge.ok(["text": text as Any? ?? NSNull(), "cancelled": text == nil && error == nil,
      "error": error as Any? ?? NSNull()]))
  }
}

private func topController() -> UIViewController? {
  let root = UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow?.rootViewController }.first
  var current = root
  while let shown = current?.presentedViewController { current = shown }
  return current
}

// FT-08: one background-task assertion covers every running file transfer. Rust starts it
// with the first transfer and ends it with the last; if iOS takes the time back first, the
// expiry handler tells Rust to pause the transfers before the process is suspended.
@_silgen_name("hub_ios_background_transfer_expired")
private func hubIOSBackgroundTransferExpired()

private enum IOSBackgroundTransfers {
  static var task: UIBackgroundTaskIdentifier = .invalid
}

@_cdecl("hub_ios_set_transfer_assertion")
func hubIOSSetTransferAssertion(_ active: UInt8) {
  DispatchQueue.main.async {
    if active == 0 {
      let task = IOSBackgroundTransfers.task
      guard task != .invalid else { return }
      IOSBackgroundTransfers.task = .invalid
      UIApplication.shared.endBackgroundTask(task)
      return
    }
    guard IOSBackgroundTransfers.task == .invalid else { return }
    IOSBackgroundTransfers.task = UIApplication.shared.beginBackgroundTask(withName: "hub.transfer") {
      let task = IOSBackgroundTransfers.task
      IOSBackgroundTransfers.task = .invalid
      if task != .invalid { UIApplication.shared.endBackgroundTask(task) }
      hubIOSBackgroundTransferExpired()
    }
  }
}
