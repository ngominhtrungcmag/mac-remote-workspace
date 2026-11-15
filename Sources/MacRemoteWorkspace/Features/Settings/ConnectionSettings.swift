import AppCore
import SwiftUI

struct ConnectionSettings: View {
  @AppStorage("defaultSSHUsername") private var username = ""
  @AppStorage("defaultSSHPort") private var port = 22
  @AppStorage("sshLaunchMode") private var sshLaunchMode: SSHLaunchMode = .builtIn
  @AppStorage("rdpLaunchMode") private var rdpLaunchMode: RdpLaunchMode = .external
  @AppStorage(HostRecord.preferredProtocolKey) private var preferredProtocol = "ssh"

  @State private var rdpOptions = RdpConnectionPreferences().globalOptions
  @State private var rdpOptionsError: String?

  var body: some View {
    Form {
      Section {
        Picker(AppLocalization.string("Default protocol"), selection: $preferredProtocol) {
          Text("SSH").tag("ssh")
          Text("RDP").tag("rdp")
        }
        .pickerStyle(.segmented)
      } footer: {
        Text(AppLocalization.string("Used when opening a host that supports both SSH and RDP."))
          .foregroundStyle(.secondary)
      }
      Section {
        Picker(AppLocalization.string("Open SSH sessions in"), selection: $sshLaunchMode) {
          ForEach(SSHLaunchMode.allCases) { Text($0.localizedTitle).tag($0) }
        }
        TextField(AppLocalization.string("Default username"), text: $username, prompt: Text(NSUserName()))
        TextField(AppLocalization.string("Default port"), value: $port, format: .number.grouping(.never))
          .onChange(of: port) { _, new in port = min(max(new, 1), 65535) }
      } header: {
        Text("SSH")
      } footer: {
        Text(AppLocalization.string("External terminal uses the system ssh and prompts for passwords itself."))
          .foregroundStyle(.secondary)
        Text(AppLocalization.string("Used for hosts that have no saved connection settings."))
          .foregroundStyle(.secondary)
      }
      Section(AppLocalization.string("Remote Desktop")) {
        Picker(AppLocalization.string("Default launch mode"), selection: $rdpLaunchMode) {
          ForEach(RdpLaunchMode.allCases) { Text($0.localizedTitle).tag($0) }
        }
        RdpConnectionOptionsView(options: $rdpOptions)
        if let rdpOptionsError { Text(rdpOptionsError).foregroundStyle(.red) }
      }
    }
    .formStyle(.grouped)
    .onChange(of: rdpOptions) { _, options in
      do {
        try RdpConnectionPreferences().saveGlobal(options)
        rdpOptionsError = nil
      } catch { rdpOptionsError = error.localizedDescription }
    }
  }
}

#if DEBUG
#Preview("ConnectionSettings") {
  ConnectionSettings().frame(width: 560, height: 440)
}

#endif
