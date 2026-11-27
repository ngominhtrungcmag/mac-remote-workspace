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
  var localizedTitle: String { AppLocalization.string(rawValue) }
}

/// A single background read; no filesystem or SQLite work in the SwiftUI render path.
struct RdpLaunchPreparation: Sendable {
  let credentialRefs: [CredentialRefRecord]
  let defaults: (port: Int, username: String, credentialRefID: String?, sshTunnelHostID: String?)?
  let bastionHosts: [HostRecord]
  let clientAvailable: Bool
  let sharedFolder: URL?

  func shouldAutoLaunchEmbedded(mode: RdpLaunchMode, automaticallyConnect: Bool) -> Bool {
    guard automaticallyConnect, mode == .embedded, let defaults, defaults.sshTunnelHostID == nil,
          let ref = defaults.credentialRefID else { return false }
    return credentialRefs.contains { $0.id == ref }
      && !defaults.username.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
  }

  static func load(
    hostID: String, launcher: RdpClientLaunching, sharedFolderPath: String? = nil,
    openRepository: @escaping @Sendable () throws -> SQLiteHostRepository = {
      try AppServices.shared.openHostRepository()
    }
  ) async throws -> Self {
    let result = try await Task.detached(priority: .userInitiated) {
      let repository = try openRepository()
      return try Self(
        credentialRefs: repository.listCredentialRefs().sorted { a, b in
          if (a.kind == .rdpPassword) != (b.kind == .rdpPassword) { return a.kind == .rdpPassword }
          return a.label.localizedCaseInsensitiveCompare(b.label) == .orderedAscending
        },
        defaults: repository.rdpProfileDetails(hostID: hostID),
        bastionHosts: repository.listHosts().filter { $0.id != hostID && $0.protocols.contains("ssh") },
        clientAvailable: launcher.isClientAvailable(),
        sharedFolder: sharedFolderPath.flatMap { try? RdpSharedFolder.validate($0) }
      )
    }.value
    try Task.checkCancellation()
    return result
  }
}

struct RdpLaunchSheet: View {
  @Environment(\.appServices) private var services
  @Environment(\.dismiss) private var dismiss
  @Environment(\.openWindow) private var openWindow
  let host: HostRecord
  let launcher: RdpClientLaunching
  let automaticallyConnect: Bool

  @AppStorage("rdpLaunchMode") private var preferredLaunchMode: RdpLaunchMode = .external
  @State private var selectedLaunchMode: RdpLaunchMode?
  private var launchMode: RdpLaunchMode { selectedLaunchMode ?? preferredLaunchMode }
  @State private var portString: String = "3389"
  @State private var launchState: RdpLaunchState = .idle
  @State private var copiedNotice: Bool = false
  @State private var username: String = ""
  @State private var credentialRefs: [CredentialRefRecord] = []
  @State private var bastionHosts: [HostRecord] = []
  @State private var selectedSSHTunnelHostID: String?
  @State private var selectedCredentialID: String?
  @State private var embeddedError: String?
  @State private var didPrepareConnection = false
  @State private var isPreparing = true
  @State private var isClientAvailable = false
  @State private var sharedFolderPath: String?
  @State private var embeddedTask: Task<Void, Never>?
  @State private var externalTask: Task<Void, Never>?

  init(host: HostRecord, launcher: RdpClientLaunching = RdpLauncher(), automaticallyConnect: Bool = true) {
    self.host = host
    self.launcher = launcher
    self.automaticallyConnect = automaticallyConnect
  }

  private var parsedPort: UInt16? {
    guard let port = UInt16(portString), (1...65535).contains(port) else {
      return nil
    }
    return port
  }

  private var portValidationError: String? {
    if parsedPort == nil {
      return AppLocalization.string("Port must be an integer between 1 and 65535.")
    }
    return nil
  }

  private var endpointString: String? {
    guard let port = parsedPort else { return nil }
    return try? RdpLauncher.formatEndpoint(address: host.address, port: port)
  }

  var body: some View {
    NavigationStack {
        Form {
          if isPreparing { ProgressView() }
          if launchMode == .external, let embeddedError {
            Text(embeddedError).foregroundStyle(.red)
          }
          Section {
            HStack { EnvironmentBadge(environment: host.environment); Spacer() }
          }
          Section(AppLocalization.string("Connection Mode")) {
            Picker(AppLocalization.string("Mode"), selection: Binding(get: { launchMode }, set: { mode in
              selectedLaunchMode = mode
              preferredLaunchMode = mode
            })) {
              ForEach(RdpLaunchMode.allCases) { mode in
                Text(mode.localizedTitle).tag(mode)
              }
            }
            .pickerStyle(.segmented)

            if launchMode == .embedded {
              Picker(AppLocalization.string("SSH Bastion Tunnel"), selection: $selectedSSHTunnelHostID) {
                Text(AppLocalization.string("None (Direct)")).tag(nil as String?)
                ForEach(bastionHosts) { Text($0.displayName).tag(Optional($0.id)) }
              }
              Text(AppLocalization.string("Embedded RDP authenticates with NLA using a saved Apple Keychain credential. Use DOMAIN\\user or user@domain for domain accounts."))
                .font(.caption)
                .foregroundStyle(.secondary)
            } else {
              Text(AppLocalization.string("Opens the connection in Microsoft Windows App, which must be installed."))
                .font(.caption)
                .foregroundStyle(.secondary)
            }
          }

          Section(AppLocalization.string("Host & Endpoint")) {
            LabeledContent(AppLocalization.string("Host")) {
              Text(host.displayName)
                .bold()
            }
            LabeledContent(AppLocalization.string("Address")) {
              Text(host.address)
                .monospaced()
            }
            VStack(alignment: .leading, spacing: 4) {
              TextField(AppLocalization.string("Port"), text: $portString)
                .textFieldStyle(.roundedBorder)
                .frame(width: 90)
                .onSubmit { submitPrimaryAction() }
                .accessibilityLabel(AppLocalization.string("RDP Port"))

              if let portValidationError {
                Text(portValidationError)
                  .font(.caption)
                  .foregroundStyle(.red)
              }
            }

            LabeledContent(AppLocalization.string("Full Endpoint")) {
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
                    Label(AppLocalization.string("Copy"), systemImage: copiedNotice ? "checkmark" : "doc.on.doc")
                  }
                  .buttonStyle(.borderless)
                  .accessibilityLabel(AppLocalization.string("Copy endpoint to clipboard"))
                } else {
                  Text(AppLocalization.string("Invalid port"))
                    .font(.callout)
                    .foregroundStyle(.secondary)
                }
              }
            }
          }

          if launchMode == .embedded {
            Section(AppLocalization.string("Authentication")) {
              TextField(AppLocalization.string("Username"), text: $username)
                .accessibilityLabel(AppLocalization.string("RDP Username"))
              if credentialRefs.isEmpty {
                Text(AppLocalization.string("No saved Keychain credentials. Add one in Security → Credentials."))
                  .font(.caption)
                Button(AppLocalization.string("Open Security → Credentials")) {
                  dismiss()
                  NotificationCenter.default.post(name: .openCredentialsVault, object: nil)
                }
                  .foregroundStyle(.red)
              } else {
                Picker(AppLocalization.string("Keychain Credential"), selection: $selectedCredentialID) {
                  ForEach(credentialRefs) { record in
                    Text("\(record.label) — \(record.kind.localizedTitle)").tag(Optional(record.id))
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

          if launchMode == .embedded {
            Section(AppLocalization.string("Shared Folder")) {
              Toggle(AppLocalization.string("Share a Mac folder with Windows"), isOn: Binding(
                get: { sharedFolderPath != nil },
                set: { enabled in
                  if enabled {
                    chooseSharedFolder()
                  } else {
                    sharedFolderPath = nil
                    UserDefaults.standard.removeObject(forKey: sharedFolderKey)
                  }
                }
              ))
              if let path = sharedFolderPath {
                let folder = URL(fileURLWithPath: path)
                HStack {
                  VStack(alignment: .leading) {
                    Text(folder.lastPathComponent)
                    Text(path)
                      .lineLimit(1)
                      .truncationMode(.middle)
                      .foregroundStyle(.secondary)
                  }
                  Button(AppLocalization.string("Choose…")) { chooseSharedFolder() }
                }
                let windowsPath = "\\\\tsclient\\" + RdpSharedFolder.driveName(for: folder)
                Text(AppLocalization.format(
                  "Windows can read and change files in this folder. It appears as %@.", windowsPath
                ))
                .font(.footnote)
                .foregroundStyle(.secondary)
              }
            }
          }

          if launchMode == .external {
            Section(AppLocalization.string("RDP Client Status")) {
              if isClientAvailable {
                HStack(spacing: 8) {
                  Image(systemName: "checkmark.circle.fill")
                    .foregroundStyle(.green)
                  Text(AppLocalization.string("Microsoft Windows App is available"))
                    .font(.callout)
                }
              } else {
                VStack(alignment: .leading, spacing: 6) {
                  HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill")
                      .foregroundStyle(.yellow)
                    Text(AppLocalization.string("Microsoft Windows App not found"))
                      .font(.callout.bold())
                  }
                  Text(AppLocalization.string("Windows App (or Microsoft Remote Desktop) was not found in Applications. Please install it, or copy the endpoint above to connect manually."))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
              }
            }

            Section(AppLocalization.string("Session Lifecycle & Security")) {
              VStack(alignment: .leading, spacing: 6) {
                Text(AppLocalization.string("External Client Handoff"))
                  .font(.caption.bold())
                Text(AppLocalization.string("No credentials, passwords, or arbitrary URI attributes are passed to the external client. Sign in inside Windows App."))
                  .font(.caption)
                  .foregroundStyle(.secondary)
                Text(AppLocalization.string("Notice: Mac Remote Workspace can track that the client was launched, but remote connection status, authentication, and session lifetime remain strictly inside Windows App."))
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
                  Text(AppLocalization.string("Launching Windows App…"))
                    .font(.callout)
                }
              case .launched:
                HStack(spacing: 8) {
                  Image(systemName: "arrow.up.forward.app.fill")
                    .foregroundStyle(.blue)
                  VStack(alignment: .leading, spacing: 2) {
                    Text(AppLocalization.string("Windows App launched"))
                      .font(.callout.bold())
                    Text(AppLocalization.string("Connection status unavailable (managed externally)."))
                      .font(.caption)
                      .foregroundStyle(.secondary)
                  }
                }
              case .failed(let message):
                HStack(spacing: 8) {
                  Image(systemName: "xmark.circle.fill")
                    .foregroundStyle(.red)
                  VStack(alignment: .leading, spacing: 2) {
                    Text(AppLocalization.string("Launch failed"))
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
        .disabled(isPreparing)
        .formStyle(.grouped)
        .navigationTitle(launchMode == .embedded ? AppLocalization.string("Embedded RDP Session") : AppLocalization.string("Launch External RDP"))
        .toolbar {
          ToolbarItem(placement: .cancellationAction) {
            Button(AppLocalization.string("Close")) {
              dismiss()
            }
          }

          ToolbarItem(placement: .confirmationAction) {
            if launchMode == .embedded {
              Button {
                startEmbeddedSession()
              } label: {
                Label(AppLocalization.string("Connect"), systemImage: "display")
              }
              .keyboardShortcut(.defaultAction)
              .disabled(isPreparing || endpointString == nil || credentialRefs.isEmpty)
              .accessibilityLabel(AppLocalization.string("Connect embedded RDP"))
            } else {
              Button {
                performLaunch()
              } label: {
                Label(AppLocalization.string("Launch Windows App"), systemImage: "arrow.up.forward.app")
              }
              .keyboardShortcut(.defaultAction)
              .disabled(isPreparing || !isClientAvailable || endpointString == nil || launchState == .launching)
              .accessibilityLabel(AppLocalization.string("Launch Windows App"))
            }
          }
        }
        .frame(minWidth: 480, minHeight: 520)
        .onDisappear {
          embeddedTask?.cancel()
          externalTask?.cancel()
        }
        .task {
          guard !didPrepareConnection else { return }
          didPrepareConnection = true
          do {
            let savedFolder = UserDefaults.standard.string(forKey: sharedFolderKey)
            let preparation = try await RdpLaunchPreparation.load(
              hostID: host.id, launcher: launcher, sharedFolderPath: savedFolder,
              openRepository: services.openHostRepository)
            bastionHosts = preparation.bastionHosts
            credentialRefs = preparation.credentialRefs
            isClientAvailable = preparation.clientAvailable
            sharedFolderPath = preparation.sharedFolder?.path
            if savedFolder != nil && sharedFolderPath == nil {
              UserDefaults.standard.removeObject(forKey: sharedFolderKey)
            }
            selectedCredentialID = credentialRefs.first?.id
            if let defaults = preparation.defaults {
              selectedSSHTunnelHostID = defaults.sshTunnelHostID
              if defaults.sshTunnelHostID != nil { selectedLaunchMode = .embedded }
              portString = String(defaults.port)
              username = defaults.username
              if let ref = defaults.credentialRefID, credentialRefs.contains(where: { $0.id == ref }) {
                selectedCredentialID = ref
              }
            }
            isPreparing = false
            if automaticallyConnect && launchMode == .external {
              submitPrimaryAction()
            } else if preparation.shouldAutoLaunchEmbedded(mode: launchMode, automaticallyConnect: automaticallyConnect) {
              startEmbeddedSession()
            }
          } catch is CancellationError {
            didPrepareConnection = false
          } catch {
            isPreparing = false
            embeddedError = error.localizedDescription
          }
        }
    }
  }

  private func submitPrimaryAction() {
    guard !isPreparing, endpointString != nil else { return }
    if launchMode == .embedded {
      if !credentialRefs.isEmpty { startEmbeddedSession() }
    } else if isClientAvailable, launchState != .launching {
      performLaunch()
    }
  }

  private var sharedFolderKey: String { "rdpSharedFolder.\(host.id)" }

  private func chooseSharedFolder() {
    let panel = NSOpenPanel()
    panel.canChooseDirectories = true
    panel.canChooseFiles = false
    panel.allowsMultipleSelection = false
    panel.canCreateDirectories = true
    panel.prompt = AppLocalization.string("Share")
    guard panel.runModal() == .OK, let url = panel.url else { return }
    sharedFolderPath = url.path
    UserDefaults.standard.set(url.path, forKey: sharedFolderKey)
  }

  private func startEmbeddedSession() {
    guard !isPreparing, let port = parsedPort else { return }
    let user = username.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !user.isEmpty else {
      embeddedError = RdpCredentialError.emptyUsername.localizedDescription
      return
    }
    guard let refID = selectedCredentialID, credentialRefs.contains(where: { $0.id == refID }) else {
      embeddedError = RdpCredentialError.missingCredentialReference.localizedDescription
      return
    }
    isPreparing = true
    embeddedTask = Task {
      defer { isPreparing = false }
      do {
        let folderPath = sharedFolderPath
        let hostID = host.id
        let bastionID = selectedSSHTunnelHostID
        let services = services
        let (repository, validatedFolder, bastionHost, bastion) = try await Task.detached(priority: .userInitiated) {
          let folder = try folderPath.map(RdpSharedFolder.validate)
          let repository = try services.openHostRepository()
          var bastionHost: HostRecord?
          var bastion: RdpSSHTunnelBastion?
          if let bastionID {
            guard let candidate = try repository.listHosts().first(where: { $0.id == bastionID && $0.id != hostID && $0.protocols.contains("ssh") }),
                  let ssh = try repository.sshConnectionSettings(hostID: candidate.id),
                  !ssh.username.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
              throw RdpSSHTunnelError.invalidEndpoint
            }
            bastionHost = candidate
            bastion = RdpSSHTunnelBastion(hostID: candidate.id, host: candidate.address, port: ssh.port,
                                         username: ssh.username, identityFilePath: ssh.keyFilePath.isEmpty ? nil : ssh.keyFilePath)
          }
          try repository.upsertRdpProfile(
            hostID: hostID, port: Int(port), username: user, credentialRefID: refID, sshTunnelHostID: bastionID)
          return (repository, folder, bastionHost, bastion)
        }.value
        guard !Task.isCancelled else { return }
        embeddedError = nil
        let verifier = NativeRdpCertificateTrustService(repository: repository)
        let refs = credentialRefs
        let resolver = RdpCredentialResolver(credentialLookup: { id in refs.first { $0.id == id } })
        let address = host.address
        let options = RdpConnectionPreferences().resolved(hostID: host.id)
        let makeSession: (RdpSessionTunnel.Endpoint?) -> NativeRdpSession = { endpoint in
          NativeRdpSession(
            configuration: RdpSessionConfiguration(
              host: address, port: Int(port), username: user, credentialRefID: refID,
              sharedFolderPath: validatedFolder?.path, options: options,
              transportHost: endpoint?.host, transportPort: endpoint?.port),
            certificateVerifier: verifier,
            credentialResolver: resolver
          )
        }
        let windowID = UUID().uuidString
        if let bastion, let bastionHost {
          RdpSessionWindowRegistry.shared.open(windowID: windowID, host: host, tunnel: RdpSessionTunnel(
            bastion: bastion, name: bastionHost.displayName, targetHostID: hostID,
            targetHost: address, targetPort: Int(port), options: options,
            knownHostsURL: services.hostTrustService.knownHostsFileURL, makeSession: makeSession))
        } else {
          RdpSessionWindowRegistry.shared.open(windowID: windowID, host: host) { makeSession(nil) }
        }
        openWindow(id: "rdp-session", value: windowID)
        dismiss()
      } catch {
        if error is RdpSSHTunnelError {
          embeddedError = AppLocalization.string("Configure an SSH username for the selected bastion.")
        } else {
          embeddedError = error.localizedDescription
        }
      }
    }
  }

  private func performLaunch() {
    guard let endpoint = endpointString else {
      launchState = .failed(AppLocalization.string("Please enter a valid port between 1 and 65535."))
      return
    }
    launchState = .launching
    externalTask = Task {
      do {
        try await launcher.launch(endpoint: endpoint)
        try Task.checkCancellation()
        launchState = .launched
        dismiss()
      } catch is CancellationError {
        return
      } catch {
        guard !Task.isCancelled else { return }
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

#if DEBUG
#Preview("RdpLaunchSheet") {
  RdpLaunchSheet(host: PreviewFixtures.host)
}
#endif
