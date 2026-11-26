import UIKit
import WebKit

// The mini app view (note 33 section 8.3, iOS): a `WKWebView` placed over Tauri's own, with nothing
// of Tauri in it. A non-persistent data store, the `xdc` scheme served by Rust, the block-all
// content rule list (only `xdc:` loads), no popups, no downloads and every media capture request
// denied. WebRTC has no public switch: the prelude Rust hands over removes it in every frame at
// document start, and Rust's engine self-test proves that before the first app opens. Rust decides
// everything (`webxdc/runner/native_view.rs`); this file only carries the engine configuration.
// One view at a time, named by Rust's generation. App Store safe: no private API.

@_silgen_name("hub_ios_webxdc_serve")
private func hubWebxdcServe(_ generation: UInt64, _ method: UnsafePointer<CChar>, _ url: UnsafePointer<CChar>,
                            _ length: UnsafeMutablePointer<Int>) -> UnsafeMutablePointer<UInt8>?
@_silgen_name("hub_ios_webxdc_free")
private func hubWebxdcFree(_ pointer: UnsafeMutablePointer<UInt8>?, _ length: Int)
@_silgen_name("hub_ios_webxdc_message")
private func hubWebxdcMessage(_ generation: UInt64, _ origin: UnsafePointer<CChar>, _ body: UnsafePointer<CChar>)
@_silgen_name("hub_ios_webxdc_navigable")
private func hubWebxdcNavigable(_ generation: UInt64, _ url: UnsafePointer<CChar>) -> Bool
@_silgen_name("hub_ios_webxdc_event")
private func hubWebxdcEvent(_ generation: UInt64, _ code: Int32, _ url: UnsafePointer<CChar>)
@_silgen_name("hub_ios_webxdc_rules")
private func hubWebxdcRules(_ generation: UInt64, _ installed: Bool)
@_silgen_name("hub_ios_webxdc_content_rules")
private func hubWebxdcContentRules() -> UnsafePointer<CChar>

private func onMain<T>(_ work: () -> T) -> T {
  Thread.isMainThread ? work() : DispatchQueue.main.sync(execute: work)
}

@_cdecl("hub_ios_webxdc_open")
func hubIOSWebxdcOpen(_ generation: UInt64, _ url: UnsafePointer<CChar>?, _ script: UnsafePointer<CChar>?,
                      _ x: Double, _ y: Double, _ width: Double, _ height: Double) -> Int32 {
  guard let url, let script else { return 0 }
  let address = String(cString: url)
  let prelude = String(cString: script)
  return onMain { IOSWebxdcRunner.open(generation, address, prelude, CGRect(x: x, y: y, width: width, height: height)) ? 1 : 0 }
}

@_cdecl("hub_ios_webxdc_close")
func hubIOSWebxdcClose(_ generation: UInt64) -> Bool {
  onMain { IOSWebxdcRunner.close(generation) }
}

@_cdecl("hub_ios_webxdc_evaluate")
func hubIOSWebxdcEvaluate(_ generation: UInt64, _ script: UnsafePointer<CChar>?) -> Bool {
  guard let script else { return false }
  let source = String(cString: script)
  return onMain {
    guard let view = IOSWebxdcRunner.current(generation) else { return false }
    view.evaluateJavaScript(source, completionHandler: nil)
    return true
  }
}

@_cdecl("hub_ios_webxdc_set_visible")
func hubIOSWebxdcSetVisible(_ generation: UInt64, _ visible: Bool) -> Int32 {
  onMain {
    guard let view = IOSWebxdcRunner.current(generation) else { return -1 }
    view.isHidden = !visible
    return view.isHidden ? 0 : 1
  }
}

@_cdecl("hub_ios_webxdc_set_bounds")
func hubIOSWebxdcSetBounds(_ generation: UInt64, _ x: Double, _ y: Double, _ width: Double, _ height: Double) -> Bool {
  onMain {
    guard let view = IOSWebxdcRunner.current(generation) else { return false }
    view.frame = IOSWebxdcRunner.frame(CGRect(x: x, y: y, width: width, height: height))
    return true
  }
}

@_silgen_name("hub_ios_webxdc_snapshot_result")
private func hubWebxdcSnapshotResult(_ generation: UInt64, _ value: UnsafePointer<CChar>?)

// The runtime-e2e probe's read of the hostile fixture's state; Rust asks only in a runtime-e2e build.
@_cdecl("hub_ios_webxdc_snapshot_request")
func hubIOSWebxdcSnapshotRequest(_ generation: UInt64) -> Bool {
  onMain {
    guard let view = IOSWebxdcRunner.current(generation) else { return false }
    view.evaluateJavaScript("JSON.stringify(window.__WEBXDC_PROBE__ ?? null)") { value, _ in
      let text = (value as? String) ?? "null"
      text.withCString { hubWebxdcSnapshotResult(generation, $0) }
    }
    return true
  }
}

private enum WebxdcEvent: Int32 {
  case newWindow = 1, download = 2, pageStarted = 3, pageFinished = 4, rendererGone = 5
}

private final class IOSWebxdcRunner: NSObject, WKNavigationDelegate, WKUIDelegate {
  private static var runner: IOSWebxdcRunner?
  private static var pauseObserver: NSObjectProtocol?

  let generation: UInt64
  let view: WKWebView

  static func current(_ generation: UInt64) -> WKWebView? {
    runner.flatMap { $0.generation == generation ? $0.view : nil }
  }

  static func open(_ generation: UInt64, _ url: String, _ prelude: String, _ box: CGRect) -> Bool {
    guard runner == nil, let target = URL(string: url), let main = mainWebView(), let host = main.superview else { return false }
    let built = IOSWebxdcRunner(generation: generation, prelude: prelude)
    runner = built
    built.view.frame = frame(box)
    host.addSubview(built.view)
    if pauseObserver == nil {
      // Backgrounding hides the view at once; Rust closes it as well.
      pauseObserver = NotificationCenter.default.addObserver(
        forName: UIApplication.willResignActiveNotification, object: nil, queue: .main) { _ in
        runner?.view.isHidden = true
      }
    }
    built.installRulesThenLoad(target)
    return true
  }

  static func close(_ generation: UInt64) -> Bool {
    guard let built = runner, built.generation == generation else { return false }
    runner = nil
    built.view.stopLoading()
    built.view.configuration.userContentController.removeScriptMessageHandler(forName: "ipc")
    built.view.configuration.userContentController.removeAllUserScripts()
    built.view.navigationDelegate = nil
    built.view.uiDelegate = nil
    built.view.removeFromSuperview()
    // The non-persistent store lives only as long as this view.
    return true
  }

  /// CSS pixels of Tauri's view (points; its scroll view never moves) in its superview.
  static func frame(_ box: CGRect) -> CGRect {
    let origin = mainWebView()?.frame.origin ?? .zero
    return CGRect(x: origin.x + box.minX, y: origin.y + box.minY,
                  width: max(1, box.width), height: max(1, box.height))
  }

  private static func mainWebView() -> WKWebView? {
    let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
    for window in windows {
      if let found = firstWebView(in: window, excluding: runner?.view) { return found }
    }
    return nil
  }

  private static func firstWebView(in view: UIView, excluding: WKWebView?) -> WKWebView? {
    if let web = view as? WKWebView, web !== excluding { return web }
    for child in view.subviews {
      if let found = firstWebView(in: child, excluding: excluding) { return found }
    }
    return nil
  }

  private init(generation: UInt64, prelude: String) {
    self.generation = generation
    let configuration = WKWebViewConfiguration()
    configuration.websiteDataStore = .nonPersistent()
    configuration.preferences.javaScriptCanOpenWindowsAutomatically = false
    configuration.preferences.isFraudulentWebsiteWarningEnabled = false
    configuration.mediaTypesRequiringUserActionForPlayback = .all
    configuration.dataDetectorTypes = []
    // `window.ipc` is wry's bridge shape, which the app's `webxdc.js` posts to.
    let bridge = """
      (() => {
        if (window.ipc) return;
        const handler = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.ipc;
        if (!handler) return;
        Object.defineProperty(window, 'ipc', { value: Object.freeze({ postMessage(message) { handler.postMessage(String(message)); } }) });
      })();
      """
    configuration.userContentController.addUserScript(
      WKUserScript(source: prelude + "\n" + bridge, injectionTime: .atDocumentStart, forMainFrameOnly: false))
    let messages = IOSWebxdcMessages(generation: generation)
    configuration.userContentController.add(messages, name: "ipc")
    let schemes = IOSWebxdcSchemeHandler(generation: generation)
    configuration.setURLSchemeHandler(schemes, forURLScheme: "xdc")
    view = WKWebView(frame: .zero, configuration: configuration)
    super.init()
    view.allowsLinkPreview = false
    view.isOpaque = false
    view.scrollView.contentInsetAdjustmentBehavior = .never
    view.navigationDelegate = self
    view.uiDelegate = self
  }

  /// Load nothing until the block-all rule list is in place; a failed compile never loads the app.
  private func installRulesThenLoad(_ target: URL) {
    let json = String(cString: hubWebxdcContentRules())
    WKContentRuleListStore.default().compileContentRuleList(
      forIdentifier: "yappers-webxdc-block-all", encodedContentRuleList: json) { [weak self] list, _ in
      DispatchQueue.main.async {
        guard let self, IOSWebxdcRunner.runner === self else { return }
        guard let list else {
          hubWebxdcRules(self.generation, false)
          return
        }
        self.view.configuration.userContentController.add(list)
        hubWebxdcRules(self.generation, true)
        self.view.load(URLRequest(url: target))
      }
    }
  }

  private func report(_ event: WebxdcEvent, _ url: URL?) {
    hubWebxdcEvent(generation, event.rawValue, url?.absoluteString ?? "")
  }

  func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
               decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
    guard action.targetFrame != nil else {
      report(.newWindow, action.request.url)
      decisionHandler(.cancel)
      return
    }
    let url = action.request.url?.absoluteString ?? ""
    decisionHandler(hubWebxdcNavigable(generation, url) ? .allow : .cancel)
  }

  func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse,
               decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void) {
    if response.canShowMIMEType {
      decisionHandler(.allow)
    } else {
      report(.download, response.response.url)
      decisionHandler(.cancel)
    }
  }

  func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
    report(.pageStarted, webView.url)
  }

  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    report(.pageFinished, webView.url)
  }

  // A content process the app crashed takes only this view's page down; it is never reloaded.
  // The host closes the view and offers the person Reload.
  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
    webView.isHidden = true
    report(.rendererGone, webView.url)
  }

  func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
               for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
    report(.newWindow, action.request.url)
    return nil
  }

  @available(iOS 15.0, *)
  func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
               initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
               decisionHandler: @escaping (WKPermissionDecision) -> Void) {
    decisionHandler(.deny)
  }

  @available(iOS 15.0, *)
  func webView(_ webView: WKWebView, requestDeviceOrientationAndMotionPermissionFor origin: WKSecurityOrigin,
               initiatedByFrame frame: WKFrameInfo, decisionHandler: @escaping (WKPermissionDecision) -> Void) {
    decisionHandler(.deny)
  }

}

/// The bridge: messages from frames of the app's origin, forwarded with that origin.
private final class IOSWebxdcMessages: NSObject, WKScriptMessageHandler {
  let generation: UInt64

  init(generation: UInt64) { self.generation = generation }

  func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
    guard let body = message.body as? String else { return }
    let origin = message.frameInfo.securityOrigin
    hubWebxdcMessage(generation, "\(origin.protocol)://\(origin.host)", body)
  }
}

/// The `xdc` scheme: every file comes from Rust's verified archive, or the request fails.
private final class IOSWebxdcSchemeHandler: NSObject, WKURLSchemeHandler {
  let generation: UInt64

  init(generation: UInt64) { self.generation = generation }

  func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
    guard let url = task.request.url else {
      task.didFailWithError(URLError(.badURL))
      return
    }
    var length = 0
    let framed = hubWebxdcServe(generation, task.request.httpMethod ?? "GET", url.absoluteString, &length)
    guard let framed else {
      task.didFailWithError(URLError(.resourceUnavailable))
      return
    }
    let bytes = Data(bytes: framed, count: length)
    hubWebxdcFree(framed, length)
    guard let decoded = IOSWebxdcResponse(framed: bytes),
          let response = HTTPURLResponse(url: url, statusCode: decoded.status, httpVersion: "HTTP/1.1",
                                         headerFields: decoded.headers) else {
      task.didFailWithError(URLError(.cannotParseResponse))
      return
    }
    task.didReceive(response)
    task.didReceive(decoded.body)
    task.didFinish()
  }

  func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}
}

/// Rust's framed response (`native_view.rs`): the status line, `name: value` headers, an empty line, the body.
struct IOSWebxdcResponse {
  let status: Int
  let headers: [String: String]
  let body: Data

  init?(framed: Data) {
    let separator = Data("\n\n".utf8)
    guard let end = framed.range(of: separator),
          let head = String(data: framed.subdata(in: framed.startIndex..<end.lowerBound), encoding: .utf8) else { return nil }
    let lines = head.components(separatedBy: "\n")
    guard let status = Int(lines[0]), (100...599).contains(status) else { return nil }
    var headers: [String: String] = [:]
    for line in lines.dropFirst() {
      guard let colon = line.range(of: ": ") else { return nil }
      headers[String(line[..<colon.lowerBound])] = String(line[colon.upperBound...])
    }
    self.status = status
    self.headers = headers
    self.body = framed.subdata(in: end.upperBound..<framed.endIndex)
  }
}
