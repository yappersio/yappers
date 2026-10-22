import Foundation
import Security
import LocalAuthentication
import CryptoKit

// Native-only, synchronous entry point called on Rust's blocking pool. Fixed-size buffers
// belong to Rust and are zeroized there; no DEK or KEK is serialized to the WebView.
@_cdecl("hub_ios_biometric")
public func iosBiometric(_ operation: Int32, _ aliasRaw: UnsafePointer<CChar>,
  _ titleRaw: UnsafePointer<CChar>, _ fallbackRaw: UnsafePointer<CChar>,
  _ input: UnsafePointer<UInt8>, _ output: UnsafeMutablePointer<UInt8>) -> Int32 {
  let context = LAContext()
  context.localizedReason = String(cString: titleRaw)
  context.localizedFallbackTitle = String(cString: fallbackRaw)
  context.localizedCancelTitle = String(cString: fallbackRaw)
  context.touchIDAuthenticationAllowableReuseDuration = 0
  defer { context.invalidate() }
  if operation == 0 { return context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil) ? 0 : 1 }
  let alias = String(cString: aliasRaw)
  guard alias.hasPrefix("hub.vault.biometric.v1."), alias.utf8.count <= 128 else { return 1 }
  let base: [String: Any] = [kSecClass as String: kSecClassGenericPassword,
    kSecAttrService as String: "io.yappers.biometric.v1", kSecAttrAccount as String: alias,
    kSecAttrSynchronizable as String: false]
  if operation == 3 { SecItemDelete(base as CFDictionary); return 0 }
  guard operation == 1 || operation == 2 else { return 1 }
  var availableError: NSError?
  guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &availableError) else {
    NSLog("Yappers biometric policy status=%ld", availableError?.code ?? 0)
    if operation == 2 && (availableError?.code == LAError.biometryNotEnrolled.rawValue ||
      availableError?.code == LAError.passcodeNotSet.rawValue) { return 3 }
    return availableError?.code == LAError.biometryLockout.rawValue ? 5 : 1
  }
  var keepNewItem = false
  defer { if operation == 1 && !keepNewItem { SecItemDelete(base as CFDictionary) } }
  if operation == 1 {
    guard let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly,
      .biometryCurrentSet, nil) else { return 1 }
    var random = Data(count: 32)
    defer { random.resetBytes(in: 0..<random.count) }
    let status = random.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, 32, $0.baseAddress!) }
    guard status == errSecSuccess else { return 1 }
    SecItemDelete(base as CFDictionary)
    var add = base
    add[kSecAttrAccessControl as String] = access
    add[kSecValueData as String] = random
    let added = SecItemAdd(add as CFDictionary, nil)
    guard added == errSecSuccess else {
      NSLog("Yappers biometric add status=%d", added)
      return 1
    }
  }
  var query = base
  query[kSecReturnData as String] = true
  query[kSecMatchLimit as String] = kSecMatchLimitOne
  query[kSecUseAuthenticationContext as String] = context
  var found: CFTypeRef?
  let status = SecItemCopyMatching(query as CFDictionary, &found)
  NSLog("Yappers biometric read operation=%d status=%d", operation, status)
  guard status == errSecSuccess, var key = found as? Data, key.count == 32 else {
    if status == errSecItemNotFound { return 3 }
    if status == errSecUserCanceled { return 2 }
    var error: NSError?
    if !context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error),
      error?.code == LAError.biometryLockout.rawValue { return 5 }
    return status == errSecAuthFailed ? 4 : 1
  }
  found = nil
  defer { key.resetBytes(in: 0..<key.count) }
  let aad = Data(bytes: input, count: 32)
  do {
    let symmetric = SymmetricKey(data: key)
    if operation == 1 {
      var dek = Data(bytes: input.advanced(by: 32), count: 32)
      defer { dek.resetBytes(in: 0..<dek.count) }
      let sealed = try AES.GCM.seal(dek, using: symmetric, authenticating: aad)
      // Existing Rust sidecar contract: 12-byte nonce plus 32-byte ciphertext and 16-byte tag.
      sealed.nonce.withUnsafeBytes { output.update(from: $0.bindMemory(to: UInt8.self).baseAddress!, count: 12) }
      sealed.ciphertext.copyBytes(to: output.advanced(by: 12), count: 32)
      sealed.tag.copyBytes(to: output.advanced(by: 44), count: 16)
      keepNewItem = true
    } else {
      let nonce = try AES.GCM.Nonce(data: Data(bytes: input.advanced(by: 32), count: 12))
      let box = try AES.GCM.SealedBox(nonce: nonce,
        ciphertext: Data(bytes: input.advanced(by: 44), count: 32), tag: Data(bytes: input.advanced(by: 76), count: 16))
      var dek = try AES.GCM.open(box, using: symmetric, authenticating: aad)
      defer { dek.resetBytes(in: 0..<dek.count) }
      guard dek.count == 32 else { return 3 }
      dek.copyBytes(to: output, count: 32)
    }
    return 0
  } catch { return 3 }
}
