import Foundation

/// FR-026 / TC-019: remote terminal output may never write the clipboard (OSC 52) or
/// carry hyperlinks (OSC 8). All OSC sequences are stripped (chunk-boundary safe);
/// a link may only be opened via `validatedLinkURL` after user confirmation of the full URL.
public struct TerminalSecurityPolicy: Sendable {
  public static let maxURLLength = 2048
  private enum State { case normal, esc, osc, oscEsc }
  private var state = State.normal

  public init() {}

  /// Strips every OSC sequence (ESC ] ... BEL|ESC \). Unterminated OSC is dropped until terminated.
  public mutating func sanitize(_ input: String) -> String {
    var out = String.UnicodeScalarView()
    for s in input.unicodeScalars {
      switch state {
      case .normal:
        if s == "\u{1B}" { state = .esc } else { out.append(s) }
      case .esc:
        if s == "]" {
          state = .osc
        } else if s != "\u{1B}" {
          out.append("\u{1B}")
          out.append(s)
          state = .normal
        }
      case .osc:
        if s == "\u{07}" { state = .normal } else if s == "\u{1B}" { state = .oscEsc }
      case .oscEsc:
        if s == "\\" { state = .normal } else if s != "\u{1B}" { state = .osc }
      }
    }
    return String(out)
  }

  /// Returns a URL safe to offer for confirmed opening: http/https only, host required,
  /// no control/whitespace chars, no userinfo, bounded length. Otherwise nil.
  public static func validatedLinkURL(_ raw: String) -> URL? {
    guard !raw.isEmpty, raw.utf8.count <= maxURLLength,
      !raw.unicodeScalars.contains(where: {
        $0.value < 0x21 || $0.value == 0x7F || ($0.value >= 0x80 && $0.value < 0xA0)
      }),
      let url = URL(string: raw), let scheme = url.scheme?.lowercased(),
      scheme == "http" || scheme == "https",
      let host = url.host, !host.isEmpty, url.user == nil, url.password == nil
    else { return nil }
    return url
  }
}
