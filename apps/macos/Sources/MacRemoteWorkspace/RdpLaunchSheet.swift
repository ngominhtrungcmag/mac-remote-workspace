import AppCore
import SwiftUI

extension Notification.Name {
  /// Asks the shell to navigate to Security → Credentials.
  static let openCredentialsVault = Notification.Name("openCredentialsVault")
}

enum RdpLaunchMode: String, CaseIterable, Identifiable {
  case embedded = "Embedded (Native)"
  case external = "External Windows App"
  var id: String { rawValue }
}

struct RdpLaunchSheet: View {
  @Environment(\.dismiss) private var dismiss
  let host: HostRecord
  let launcher: RdpClientLaunching

  @AppStorage("rdpLaunchMode") private var launchMode: RdpLaunchMode = .external
  @State private var activeEmbeddedSession: NativeRdpSession?
  @State private var portString: String = "3389"
  @State private var launchState: RdpLaunchState = .idle
  @State private var copiedNotice: Bool = false
  @State private var username: String = ""
  @State private var credentialRefs: [CredentialRefRecord] = []
  @State private var selectedCredentialID: String?
  @State private var embeddedError: String?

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
    if let session = activeEmbeddedSession {
      RdpEmbeddedSessionView(host: host, session: session, onReconnect: startEmbeddedSession)
        .id(ObjectIdentifier(session))  // fresh view (and disconnect of the old one) per session
    } else {
      NavigationStack {
        Form {
          Section {
            HStack { EnvironmentBadge(environment: host.environment); Spacer() }
          }
          Section("Connection Mode") {
            Picker("Mode", selection: $launchMode) {
              ForEach(RdpLaunchMode.allCases) { mode in
                Text(mode.rawValue).tag(mode)
              }
            }
            .pickerStyle(.segmented)

            if launchMode == .embedded {
              Text("Embedded RDP authenticates with NLA using a saved Apple Keychain credential. Use DOMAIN\\user or user@domain for domain accounts.")
                .font(.caption)
                .foregroundStyle(.secondary)
            } else {
              Text("Delegates connection to external Microsoft Windows App via rdp:// URI scheme. Requires Windows App installed.")
                .font(.caption)
                .foregroundStyle(.secondary)
            }
          }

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
                .onSubmit { submitPrimaryAction() }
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

          if launchMode == .embedded {
            Section("Authentication") {
              TextField("Username", text: $username)
                .accessibilityLabel("RDP Username")
              if credentialRefs.isEmpty {
                Text("No saved Keychain credentials. Add one in Security → Credentials.")
                  .font(.caption)
                Button("Open Security → Credentials") {
                  dismiss()
                  NotificationCenter.default.post(name: .openCredentialsVault, object: nil)
                }
                  .foregroundStyle(.red)
              } else {
                Picker("Keychain Credential", selection: $selectedCredentialID) {
                  ForEach(credentialRefs) { record in
                    Text(record.label).tag(Optional(record.id))
                  }
                }
              }
              if let embeddedError {
                Text(embeddedError)
                  .font(.caption)
                  .foregroundStyle(.red)
              }
            }
          }

          if launchMode == .external {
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
        }
        .formStyle(.grouped)
        .navigationTitle(launchMode == .embedded ? "Embedded RDP Session" : "Launch External RDP")
        .toolbar {
          ToolbarItem(placement: .cancellationAction) {
            Button("Close") {
              dismiss()
            }
          }

          ToolbarItem(placement: .confirmationAction) {
            if launchMode == .embedded {
              Button {
                startEmbeddedSession()
              } label: {
                Label("Connect", systemImage: "display")
              }
              .keyboardShortcut(.defaultAction)
              .disabled(endpointString == nil || credentialRefs.isEmpty)
              .accessibilityLabel("Connect embedded RDP")
            } else {
              Button {
                performLaunch()
              } label: {
                Label("Launch Windows App", systemImage: "arrow.up.forward.app")
              }
              .keyboardShortcut(.defaultAction)
              .disabled(!isClientAvailable || endpointString == nil || launchState == .launching)
              .accessibilityLabel("Launch Windows App")
            }
          }
        }
        .frame(minWidth: 480, minHeight: 520)
        .task { loadCredentialRefs() }
      }
    }
  }

  private func submitPrimaryAction() {
    guard endpointString != nil else { return }
    if launchMode == .embedded {
      if !credentialRefs.isEmpty { startEmbeddedSession() }
    } else if isClientAvailable, launchState != .launching {
      performLaunch()
    }
  }

  private func loadCredentialRefs() {
    credentialRefs = (try? SQLiteHostRepository.openApplicationRepository().listCredentialRefs()) ?? []
    if selectedCredentialID == nil { selectedCredentialID = credentialRefs.first?.id }
    if let d = try? SQLiteHostRepository.openApplicationRepository().rdpProfileDefaults(hostID: host.id) {
      if username.isEmpty { username = d.username }
      if let ref = d.credentialRefID, credentialRefs.contains(where: { $0.id == ref }) {
        selectedCredentialID = ref
      }
    }
  }

  private func startEmbeddedSession() {
    guard let port = parsedPort else { return }
    let user = username.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !user.isEmpty else {
      embeddedError = RdpCredentialError.emptyUsername.localizedDescription
      return
    }
    guard let refID = selectedCredentialID, credentialRefs.contains(where: { $0.id == refID }) else {
      embeddedError = RdpCredentialError.missingCredentialReference.localizedDescription
      return
    }
    embeddedError = nil
    let repo = (try? SQLiteHostRepository.openApplicationRepository())
    try? repo?.upsertRdpProfile(
      hostID: host.id, port: Int(port), username: user, credentialRefID: refID)
    let verifier = repo.map { NativeRdpCertificateTrustService(repository: $0) }
      ?? NativeRdpCertificateTrustService(repository: InMemoryRdpHostTrustRepository())
    let refs = credentialRefs
    let resolver = RdpCredentialResolver(credentialLookup: { id in refs.first { $0.id == id } })
    let config = RdpSessionConfiguration(
      host: host.address,
      port: Int(port),
      username: user,
      credentialRefID: refID
    )
    let session = NativeRdpSession(
      configuration: config,
      certificateVerifier: verifier,
      credentialResolver: resolver
    )
    AppLifecycle.shared.register(session)
    activeEmbeddedSession = session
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
