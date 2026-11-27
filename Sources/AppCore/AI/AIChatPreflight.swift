import Foundation

public enum AIChatPreflight {
  public enum Rejection: Error, Equatable, Sendable { case systemPrompt, message, history }

  public static func estimatedTokens(_ text: String) -> Int {
    let nonASCII = text.unicodeScalars.reduce(into: 0) { if !$1.isASCII { $0 += 1 } }
    let ascii = text.utf8.reduce(into: 0) { if $1 < 128 { $0 += 1 } }
    return Int(ceil(Double(ascii) / 3.5 + Double(nonASCII) / 1.2))
  }

  public static func rejection(systemPrompt: String, message: String, history: String,
                               tools: String = "", tokenLimit: Int = 4096, replyReserve: Int = 1024) -> Rejection? {
    let budget = max(0, tokenLimit) - max(0, replyReserve)
    let system = estimatedTokens(systemPrompt) + estimatedTokens(tools)
    if system > budget { return .systemPrompt }
    let input = system + estimatedTokens(message)
    if input > budget { return .message }
    if input + estimatedTokens(history) > budget { return .history }
    return nil
  }
}
