import AppCore
import SwiftUI

struct RdpLaunchSheet: View {
  @Environment(\.dismiss) private var dismiss
  let host: HostRecord
  let launcher: RdpClientLaunching

  @State private var portString: String = "3389"
  @State private var launchState: RdpLaunchState = .idle
  @State private var copiedNotice: Bool = false

  init(host: HostRecord, launcher: RdpClientLaunching = RdpLauncher()) {
    self.host = host
    self.launcher = launcher
  }

  private var parsedPort: UInt16? {
    guard let port = UInt16(portString), (1...65535).contains(port) else {
      return nil
    }
    return port
  }

  private var portValidationError: String? {
    if parsedPort == nil {
      return "Port must be an integer between 1 and 65535."
    }
    return nil
  }

  private var endpointString: String? {
    guard let port = parsedPort else { return nil }
    return try? RdpLauncher.formatEndpoint(address: host.address, port: port)
  }

  private var isClientAvailable: Bool {
    launcher.isClientAvailable()
  }

  var body: some View {
    NavigationStack {
      Form {
        Section("Host & Endpoint") {
          LabeledContent("Host") {
            Text(host.displayName)
              .bold()
          }
          LabeledContent("Address") {
            Text(host.address)
              .monospaced()
          }
          VStack(alignment: .leading, spacing: 4) {
            TextField("Port", text: $portString)
              .textFieldStyle(.roundedBorder)
              .frame(width: 90)
              .accessibilityLabel("RDP Port")

            if let portValidationError {
              Text(portValidationError)
                .font(.caption)
                .foregroundStyle(.red)
            }
          }

          LabeledContent("Full Endpoint") {
            HStack(spacing: 8) {
              if let endpointString {
                Text(endpointString)
                  .font(.system(.body, design: .monospaced))
                  .textSelection(.enabled)
                Button {
                  NSPasteboard.general.clearContents()
                  NSPasteboard.general.setString(endpointString, forType: .string)
                  copiedNotice = true
                } label: {
                  Label("Copy", systemImage: copiedNotice ? "checkmark" : "doc.on.doc")
                }
                .buttonStyle(.borderless)
                .accessibilityLabel("Copy endpoint to clipboard")
              } else {
                Text("Invalid port")
                  .font(.callout)
                  .foregroundStyle(.secondary)
              }
            }
          }
        }

        Section("RDP Client Status") {
          if isClientAvailable {
            HStack(spacing: 8) {
              Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(.green)
              Text("Microsoft Windows App is available")
                .font(.callout)
            }
          } else {
            VStack(alignment: .leading, spacing: 6) {
              HStack(spacing: 8) {
                Image(systemName: "exclamationmark.triangle.fill")
                  .foregroundStyle(.yellow)
                Text("Microsoft Windows App not found")
                  .font(.callout.bold())
              }
              Text("Windows App (or Microsoft Remote Desktop) was not found in Applications. Please install it, or copy the endpoint above to connect manually.")
                .font(.caption)
                .foregroundStyle(.secondary)
            }
          }
        }

        Section("Session Lifecycle & Security") {
          VStack(alignment: .leading, spacing: 6) {
            Text("External Client Handoff")
              .font(.caption.bold())
            Text("No credentials, passwords, or arbitrary URI attributes are passed to the external client. Sign in inside Windows App.")
              .font(.caption)
              .foregroundStyle(.secondary)
            Text("Notice: Mac Remote Workspace can track that the client was launched, but remote connection status, authentication, and session lifetime remain strictly inside Windows App.")
              .font(.caption)
              .foregroundStyle(.secondary)
          }

          switch launchState {
          case .idle:
            EmptyView()
          case .launching:
            HStack(spacing: 8) {
              ProgressView()
                .controlSize(.small)
              Text("Launching Windows App…")
                .font(.callout)
            }
          case .launched:
            HStack(spacing: 8) {
              Image(systemName: "arrow.up.forward.app.fill")
                .foregroundStyle(.blue)
              VStack(alignment: .leading, spacing: 2) {
                Text("Windows App launched")
                  .font(.callout.bold())
                Text("Connection status unavailable (managed externally).")
                  .font(.caption)
                  .foregroundStyle(.secondary)
              }
            }
          case .failed(let message):
            HStack(spacing: 8) {
              Image(systemName: "xmark.circle.fill")
                .foregroundStyle(.red)
              VStack(alignment: .leading, spacing: 2) {
                Text("Launch failed")
                  .font(.callout.bold())
                Text(message)
                  .font(.caption)
                  .foregroundStyle(.red)
              }
            }
          }
        }
      }
      .formStyle(.grouped)
      .navigationTitle("Connect with RDP")
      .toolbar {
        ToolbarItem(placement: .cancellationAction) {
          Button("Close") {
            dismiss()
          }
        }

        ToolbarItem(placement: .confirmationAction) {
          Button {
            performLaunch()
          } label: {
            Label("Launch Windows App", systemImage: "arrow.up.forward.app")
          }
          .buttonStyle(.borderedProminent)
          .disabled(!isClientAvailable || endpointString == nil || launchState == .launching)
          .accessibilityLabel("Launch Windows App")
        }
      }
      .frame(minWidth: 480, minHeight: 400)
    }
  }

  private func performLaunch() {
    guard let endpoint = endpointString else {
      launchState = .failed("Please enter a valid port between 1 and 65535.")
      return
    }
    launchState = .launching
    Task {
      do {
        try await launcher.launch(endpoint: endpoint)
        launchState = .launched
      } catch {
        launchState = .failed(error.localizedDescription)
      }
    }
  }
}

enum RdpLaunchState: Equatable {
  case idle
  case launching
  case launched
  case failed(String)
}
