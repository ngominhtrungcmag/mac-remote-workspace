import AppCore
import SwiftUI

/// Modal sheet for Quick Connect (S1-02, G1).
/// Parses and previews temporary SSH/RDP targets and launches them through existing session flows
/// without saving the host to SQLite inventory or exports.
struct QuickConnectSheet: View {
  @Environment(\.appServices) private var services
  @Environment(\.dismiss) var dismiss
  @Environment(\.openWindow) private var openWindow

  @StateObject var model: QuickConnectFormModel
  @FocusState var targetFieldFocused: Bool

  private let launcher: RdpClientLaunching

  private let credentialReferenceSource: (@Sendable () throws -> [CredentialRefRecord])?

  init(
    launcher: RdpClientLaunching = RdpLauncher(),
    model: QuickConnectFormModel = QuickConnectFormModel(),
    credentialReferenceSource: (@Sendable () throws -> [CredentialRefRecord])? = nil
  ) {
    self.launcher = launcher
    _model = StateObject(wrappedValue: model)
    self.credentialReferenceSource = credentialReferenceSource
  }

  private var activeProtocol: QuickConnectProtocol {
    model.parsedTarget?.connectionProtocol ?? model.selectedProtocol
  }

  var body: some View {
    NavigationStack {
      Form {
        targetSection
        if model.isPreparing {
          ProgressView()
            .accessibilityLabel(AppLocalization.string("Quick Connect"))
        } else if let error = model.preparationError {
          Label(error, systemImage: "exclamationmark.triangle.fill")
            .foregroundStyle(.red)
            .accessibilityElement(children: .combine)
        }
        previewSection
        if activeProtocol == .ssh {
          sshAuthenticationSection
        } else {
          rdpConfigurationSection
        }
      }
      .formStyle(.grouped)
      .navigationTitle(quickConnectText("Quick Connect"))
      .toolbar {
        ToolbarItem(placement: .cancellationAction) {
          Button(AppLocalization.string("Cancel")) {
            model.clearSensitiveFields()
            dismiss()
          }
          .keyboardShortcut(.cancelAction)
        }
        ToolbarItem(placement: .confirmationAction) {
          Button {
            connect()
          } label: {
            Label(
              AppLocalization.string("Connect"),
              systemImage: activeProtocol == .ssh ? "terminal" : "display"
            )
          }
          .buttonStyle(WorkspacePrimaryButtonStyle())
          .keyboardShortcut(.defaultAction)
          .disabled(!canConnect)
          .accessibilityLabel(AppLocalization.string("Connect"))
        }
      }
      .frame(minWidth: 500, minHeight: 460)
      .onAppear {
        targetFieldFocused = true
      }
      .task {
        await model.prepare(launcher: launcher, credentialReferenceSource: credentialReferenceSource ?? services.credentialRefListing)
      }
      .onDisappear {
        model.clearSensitiveFields()
      }
    }
  }

  // MARK: - Actions

  var canConnect: Bool {
    !model.isPreparing && model.canConnect
      && (activeProtocol != .rdp || model.rdpLaunchMode != .external || model.isRdpClientAvailable)
  }

  func connect() {
    guard canConnect else { return }
    guard let plan = model.validateForConnect() else { return }

    switch plan {
    case .ssh(let target, let environment, let authentication):
      let entry = QuickConnectSessionRegistry.shared.open(
        target: target,
        environment: environment,
        authentication: authentication
      )
      SSHWindowOpenRequests.shared.request(hostID: entry.windowID)
      openWindow(id: "quick-connect-ssh-session", value: entry.windowID)
      model.clearSensitiveFields()
      dismiss()

    case .rdpEmbedded(let target, let environment, let username, let credentialRefID):
      let tempHost = QuickConnectSessionRegistry.makeTemporaryHost(
        for: target,
        environment: environment
      )
      let options = RdpConnectionPreferences().globalOptions
      let makeSession = QuickConnectRdpSessionResources.makeEmbeddedSessionFactory(
        target: target,
        username: username,
        credentialRefID: credentialRefID,
        options: options,
        fallbackCredentialRefs: model.credentialRefs
      )
      let windowID = UUID().uuidString
      RdpSessionWindowRegistry.shared.open(windowID: windowID, host: tempHost, makeSession: makeSession)
      openWindow(id: "rdp-session", value: windowID)
      model.clearSensitiveFields()
      dismiss()

    case .rdpExternal(_, let endpoint):
      model.launchState = .launching
      Task {
        do {
          try await launcher.launch(endpoint: endpoint)
          model.launchState = .launched
          model.clearSensitiveFields()
          dismiss()
        } catch {
          model.launchState = .failed(error.localizedDescription)
        }
      }
    }
  }
}

#if DEBUG
#Preview("QuickConnectSheet") {
  QuickConnectSheet()
}
#endif
