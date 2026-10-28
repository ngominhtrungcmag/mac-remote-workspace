import SwiftUI

struct NativeSettingsView: View {
    var body: some View {
        Form {
            Section("Appearance") {
                Text("Mac Remote Workspace follows the appearance selected in System Settings.")
                    .foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .navigationTitle("Mac Remote Workspace Settings")
        .frame(minWidth: 440, minHeight: 180)
    }
}
