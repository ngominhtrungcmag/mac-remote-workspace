import AppCore
import SwiftUI

struct TerminalSettings: View {
  @Environment(\.colorScheme) private var colorScheme
  @AppStorage("terminalColorTheme") private var colorTheme: TerminalColorTheme = .system
  @AppStorage("terminalFontFamily") private var fontFamily: TerminalFontFamily = .system
  @AppStorage("terminalFontSize") private var fontSize = 13.0
  @AppStorage("terminalCursorStyle") private var cursorStyle: TerminalCursorStyle = .blinkBlock
  @AppStorage("terminalOptionAsMeta") private var optionAsMeta = true

  var body: some View {
    Form {
      Section {
        Picker(AppLocalization.string("Color theme"), selection: $colorTheme) {
          ForEach(TerminalColorTheme.allCases) { Text($0.localizedTitle).tag($0) }
        }
        Picker(AppLocalization.string("Font family"), selection: $fontFamily) {
          ForEach(TerminalFontFamily.allCases) { Text($0.localizedTitle).tag($0) }
        }
        Stepper(value: $fontSize, in: 9...28) {
          LabeledContent(AppLocalization.string("Font size"), value: AppLocalization.format("%1$@ pt", String(describing: Int(fontSize))))
        }
        Picker(AppLocalization.string("Cursor"), selection: $cursorStyle) {
          ForEach(TerminalCursorStyle.allCases) { Text($0.localizedTitle).tag($0) }
        }
        Toggle(isOn: $optionAsMeta) {
          Text(AppLocalization.string("Use Option as Meta key"))
          Text(AppLocalization.string("Turn off to type special characters with Option."))
        }
        .accessibilityLabel(AppLocalization.string("Use Option as Meta key"))
        .accessibilityHint(AppLocalization.string("Turn off to type special characters with Option."))
      }
      Section(AppLocalization.string("Preview")) {
        Text("user@host:~$ ls -la")
          .font(fontFamily.swiftUIFont(size: fontSize))
          .foregroundColor(Color(nsColor: colorTheme.foregroundColor(for: colorScheme)))
          .frame(maxWidth: .infinity, alignment: .leading)
          .padding(8)
          .background(Color(nsColor: colorTheme.backgroundColor(for: colorScheme)))
      }
    }
    .formStyle(.grouped)
  }
}

#if DEBUG
#Preview("TerminalSettings") {
  TerminalSettings().frame(width: 560, height: 440)
}

#endif
