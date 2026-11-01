import AppKit
import SwiftUI

enum AppAppearance: String, CaseIterable, Identifiable {
  case system = "System", light = "Light", dark = "Dark"
  var id: String { rawValue }

  @MainActor func apply() {
    NSApp.appearance = switch self {
    case .system: nil
    case .light: NSAppearance(named: .aqua)
    case .dark: NSAppearance(named: .darkAqua)
    }
  }
}

struct NativeSettingsView: View {
  var body: some View {
    TabView {
      GeneralSettings().tabItem { Label("General", systemImage: "gearshape") }
      TerminalSettings().tabItem { Label("Terminal", systemImage: "terminal") }
      ConnectionSettings().tabItem { Label("Connections", systemImage: "network") }
    }
    .frame(width: 500, height: 340)
  }
}

private struct GeneralSettings: View {
  @AppStorage("appearance") private var appearance: AppAppearance = .system
  @AppStorage("confirmQuit") private var confirmQuit = true

  var body: some View {
    Form {
      Picker("Appearance", selection: $appearance) {
        ForEach(AppAppearance.allCases) { Text($0.rawValue).tag($0) }
      }
      .pickerStyle(.segmented)
      Toggle(isOn: $confirmQuit) {
        Text("Confirm before quitting")
        Text("Ask when SSH/RDP sessions or SFTP transfers are still active.")
      }
    }
    .formStyle(.grouped)
    .onChange(of: appearance) { _, new in new.apply() }
  }
}

private struct TerminalSettings: View {
  @AppStorage("terminalFontSize") private var fontSize = 13.0
  @AppStorage("terminalCursorStyle") private var cursorStyle: TerminalCursorStyle = .blinkBlock
  @AppStorage("terminalOptionAsMeta") private var optionAsMeta = true

  var body: some View {
    Form {
      Section {
        Stepper(value: $fontSize, in: 9...28) {
          LabeledContent("Font size", value: "\(Int(fontSize)) pt")
        }
        Picker("Cursor", selection: $cursorStyle) {
          ForEach(TerminalCursorStyle.allCases) { Text($0.rawValue).tag($0) }
        }
        Toggle(isOn: $optionAsMeta) {
          Text("Use Option as Meta key")
          Text("Turn off to type special characters with Option.")
        }
      }
      Section("Preview") {
        Text("user@host:~$ ls -la")
          .font(.system(size: fontSize, design: .monospaced))
      }
    }
    .formStyle(.grouped)
  }
}

private struct ConnectionSettings: View {
  @AppStorage("defaultSSHUsername") private var username = ""
  @AppStorage("defaultSSHPort") private var port = 22
  @AppStorage("rdpLaunchMode") private var rdpLaunchMode: RdpLaunchMode = .external

  var body: some View {
    Form {
      Section {
        TextField("Default username", text: $username, prompt: Text(NSUserName()))
        TextField("Default port", value: $port, format: .number.grouping(.never))
          .onChange(of: port) { _, new in port = min(max(new, 1), 65535) }
      } header: {
        Text("SSH")
      } footer: {
        Text("Used for hosts that have no saved connection settings.")
          .foregroundStyle(.secondary)
      }
      Section("Remote Desktop") {
        Picker("Default launch mode", selection: $rdpLaunchMode) {
          ForEach(RdpLaunchMode.allCases) { Text($0.rawValue).tag($0) }
        }
      }
    }
    .formStyle(.grouped)
  }
}
