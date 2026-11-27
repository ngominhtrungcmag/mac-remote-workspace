import CryptoKit
import Foundation

/// SEC-T08 prerequisites; Sparkle remains responsible for installation and code-signing verification.
public enum SparkleSecurityPolicy {
  public static let automaticUpdatesEnabledByDefault = false

  public static func isValidFeedURL(_ value: String) -> Bool {
    guard !value.unicodeScalars.contains(where: { CharacterSet.whitespacesAndNewlines.union(.controlCharacters).contains($0) }),
      let url = URLComponents(string: value), url.scheme?.lowercased() == "https",
      let host = url.host, !host.isEmpty, url.user == nil, url.password == nil,
      url.fragment == nil
    else { return false }
    return url.url != nil
  }

  /// Verify the exact downloaded bytes, never a reserialized or extracted representation.
  public static func verify(payload: Data, signature: String?, publicKey: String?, feedURL: String) -> Bool {
    guard isValidFeedURL(feedURL),
      let signature, let signatureBytes = Data(base64Encoded: signature), signatureBytes.count == 64,
      let publicKey, let keyBytes = Data(base64Encoded: publicKey),
      let key = try? Curve25519.Signing.PublicKey(rawRepresentation: keyBytes)
    else { return false }
    return key.isValidSignature(signatureBytes, for: payload)
  }

  /// Inputs must come from verified release state, never preferences or Info.plist claims alone.
  public static func canEnableAutomaticUpdates(
    userOptedIn: Bool, developerIDSigned: Bool, hardenedRuntime: Bool, signedAppcastVerified: Bool
  ) -> Bool {
    userOptedIn && developerIDSigned && hardenedRuntime && signedAppcastVerified
  }
}
