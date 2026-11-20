import UIKit

/// One short background assertion for an in-process account swap. Rust keeps the
/// returned id and ends it once the new slot is open; the expiration handler ends it
/// too if iOS runs out of time first.
private var tasks: [UInt64: UIBackgroundTaskIdentifier] = [:]
private var nextTask: UInt64 = 1

@_cdecl("hub_ios_background_task_begin")
public func iosBackgroundTaskBegin() -> UInt64 {
  let begin = { () -> UInt64 in
    let id = nextTask
    nextTask += 1
    // iOS calls the expiration handler on the main thread and wants the task ended before
    // the handler returns.
    let task = UIApplication.shared.beginBackgroundTask(withName: "account-swap") {
      guard let held = tasks.removeValue(forKey: id) else { return }
      UIApplication.shared.endBackgroundTask(held)
    }
    tasks[id] = task
    return id
  }
  if Thread.isMainThread { return begin() }
  return DispatchQueue.main.sync(execute: begin)
}

@_cdecl("hub_ios_background_task_end")
public func iosBackgroundTaskEnd(_ id: UInt64) {
  let end = {
    guard let held = tasks.removeValue(forKey: id) else { return }
    UIApplication.shared.endBackgroundTask(held)
  }
  if Thread.isMainThread { end() } else { DispatchQueue.main.async(execute: end) }
}
