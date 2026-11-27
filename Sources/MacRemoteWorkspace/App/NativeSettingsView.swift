import AppKit
import SwiftUI

struct NativeSettingsView: View {
  private var agents: some View {
    MCPAgentSettingsView(model: AppLifecycle.shared.mcpAgentViewModel)
  }

  var body: some View {
    Group {
      if #available(macOS 15, *) {
        TabView {
          Tab(AppLocalization.string("General"), systemImage: "gearshape") { GeneralSettings() }
          Tab(AppLocalization.string("Terminal"), systemImage: "terminal") { TerminalSettings() }
          Tab(AppLocalization.string("Connections"), systemImage: "network") { ConnectionSettings() }
          Tab(AppLocalization.string("AI assistant"), systemImage: "sparkles") { AIProviderSettingsView() }
          Tab(AppLocalization.string("AI Agents"), systemImage: "person.2") { agents }
        }
      } else {
        TabView {
          GeneralSettings().tabItem { Label(AppLocalization.string("General"), systemImage: "gearshape") }
          TerminalSettings().tabItem { Label(AppLocalization.string("Terminal"), systemImage: "terminal") }
          ConnectionSettings().tabItem { Label(AppLocalization.string("Connections"), systemImage: "network") }
          AIProviderSettingsView().tabItem { Label(AppLocalization.string("AI assistant"), systemImage: "sparkles") }
          agents.tabItem { Label(AppLocalization.string("AI Agents"), systemImage: "person.2") }
        }
      }
    }
    .frame(minWidth: 480, idealWidth: 560, minHeight: 380, idealHeight: 440)
  }
}

#if DEBUG
#Preview("NativeSettingsView") {
  NativeSettingsView().frame(width: 560, height: 440)
}

#endif
