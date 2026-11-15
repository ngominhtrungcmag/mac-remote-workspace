import SwiftUI

enum SSHLaunchMode: String, CaseIterable, Identifiable {
  case builtIn, external

  var id: String { rawValue }
  var localizedTitle: String {
    AppLocalization.string(self == .builtIn ? "Built-in terminal" : "External terminal")
  }
}
