import UniformTypeIdentifiers
import CoreTransferable
import AppCore
import SwiftUI

struct SFTPDraggableRemoteFile: Transferable {
  let entry: SFTPFileEntry
  let client: NativeSFTPClient

  static var transferRepresentation: some TransferRepresentation {
    FileRepresentation(exportedContentType: .data) { file in
      let directory = FileManager.default.temporaryDirectory.appendingPathComponent("mrw-sftp-drag-\(UUID().uuidString)", isDirectory: true)
      try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
      do {
        let url = try await Task.detached {
          try file.client.downloadFile(from: file.entry.path, to: directory, filename: file.entry.name, overwrite: false)
        }.value
        return SentTransferredFile(url, allowAccessingOriginalFile: true)
      } catch {
        try? FileManager.default.removeItem(at: directory)
        throw error
      }
    }
  }
}

@MainActor
final class SFTPPinOpenRequests {
  static let shared = SFTPPinOpenRequests()
  private var pending: [String: (directory: String, endpoint: TaskPinEndpoint)] = [:]

  func request(endpoint: TaskPinEndpoint, directory: String) -> String {
    let windowID = TaskPinWindowID.make(hostID: endpoint.host.id)
    pending[windowID] = (directory, endpoint)
    return windowID
  }

  static func hostID(for windowID: String) -> String {
    TaskPinWindowID.hostID(for: windowID) ?? windowID
  }

  func consume(windowID: String) -> (directory: String, endpoint: TaskPinEndpoint)? {
    pending.removeValue(forKey: windowID)
  }
}

public struct SFTPBrowserSheet: View {
  @Environment(\.appServices) private var services
  let host: HostRecord
  @ObservedObject var transferQueue: SFTPTransferQueue
  @State private var viewModel: SFTPBrowserViewModel?
  let windowID: String?

  public init(host: HostRecord, transferQueue: SFTPTransferQueue, windowID: String? = nil) {
    self.host = host
    self.transferQueue = transferQueue
    self.windowID = windowID
  }

  public var body: some View {
    Group {
      if let viewModel {
        SFTPBrowserContent(host: viewModel.host, transferQueue: transferQueue, viewModel: viewModel)
      } else {
        ProgressView()
      }
    }
    .frame(minWidth: 460, idealWidth: 480, minHeight: 440, idealHeight: 520)
    .task {
      if viewModel == nil {
        let pin = windowID.flatMap { SFTPPinOpenRequests.shared.consume(windowID: $0) }
        let services = self.services
        let model = SFTPBrowserViewModel(host: pin?.endpoint.host ?? host, trustService: services.hostTrustService,
          repositoryOpener: { try services.makeHostRepositoryConnection() })
        viewModel = model
        if let pin {
          model.connectToPinnedDirectory(pin.directory, settings: pin.endpoint.settings)
        }
      }
    }
  }

  static func confirmClosing(models: [SFTPBrowserViewModel], transferQueue: SFTPTransferQueue) -> Bool {
    if transferQueue.hasActiveTransfers {
      let alert = NSAlert()
      alert.messageText = AppLocalization.string("Close SFTP window with active transfers?")
      alert.informativeText = AppLocalization.string("Closing may interrupt transfers.")
      alert.addButton(withTitle: AppLocalization.string("Keep Window Open"))
      alert.addButton(withTitle: AppLocalization.string("Close Window"))
      guard alert.runModal() == .alertSecondButtonReturn else { return false }
    }
    let dirtyModels = models.filter(\.hasUnsavedRemoteEdits)
    if !dirtyModels.isEmpty {
      let alert = NSAlert()
      alert.messageText = AppLocalization.string("Discard local edits and close?")
      alert.informativeText = AppLocalization.string("Modified local files will be deleted.")
      alert.addButton(withTitle: AppLocalization.string("Keep Window Open"))
      alert.addButton(withTitle: AppLocalization.string("Discard"))
      guard alert.runModal() == .alertSecondButtonReturn else { return false }
      dirtyModels.forEach { $0.forceDisconnectDiscardingEdits() }
    }
    return true
  }
}

struct SFTPBrowserContent: View {
  let host: HostRecord
  @ObservedObject var transferQueue: SFTPTransferQueue
  @Bindable var viewModel: SFTPBrowserViewModel
  var embedded = false

  @State private var aiConfigEntry: SFTPFileEntry?
  @State private var renameText: String = ""
  @State private var permissionsMode = "644"
  @State private var showingPermissionsDialog = false
  @State private var confirmingRotation = false
  @State private var showingRenameDialog: Bool = false
  @State private var showingNewFolderDialog: Bool = false
  @State private var newFolderName: String = ""
  @State private var saveAsName = ""
  @State private var pickingFolder = false
  @State private var saveAsEdit: SFTPPendingRemoteEdit?

  var body: some View {
    Group {
      if !viewModel.isConnected {
        if embedded {
          VStack(spacing: 0) {
            connectionForm
            if viewModel.trustChallenge == nil && viewModel.mismatchBlocked == nil {
              HStack {
                if viewModel.isConnecting {
                  Button(AppLocalization.string("Cancel"), action: viewModel.cancelTrust)
                }
                connectButton
              }
              .padding(8)
            }
          }
        } else {
          connectionDialog
        }
      } else {
        VStack(spacing: 0) {
          headerBar
          Divider()
          browserContentView
        }
        .frame(minWidth: embedded ? 0 : 850, minHeight: embedded ? 0 : 550)
      }
    }
    .confirmationDialog(
      AppLocalization.string("Delete remote item?"),
      isPresented: Binding(
        get: { !viewModel.entriesPendingDeletion.isEmpty },
        set: { if !$0 { viewModel.entriesPendingDeletion = [] } }
      ),
      titleVisibility: .visible
    ) {
      Button(AppLocalization.string("Delete"), role: .destructive) {
        viewModel.deleteConfirmedEntries()
      }
      Button(AppLocalization.string("Cancel"), role: .cancel) {
        viewModel.entriesPendingDeletion = []
      }
    } message: {
      Text(viewModel.entriesPendingDeletion.map { NativeSFTPClient.deleteConfirmationMessage(for: $0) }.joined(separator: "\n"))
    }
    .sheet(item: $aiConfigEntry, onDismiss: viewModel.cancelConfigPreview) { entry in
      SFTPConfigAISheet(host: host, fileName: entry.name) { try await viewModel.readConfigForAI(entry) }
    }
    .sheet(isPresented: $showingPermissionsDialog) {
      permissionsSheet
    }
    .sheet(isPresented: $showingRenameDialog) {
      renameSheet
    }
    .sheet(isPresented: $showingNewFolderDialog) {
      newFolderSheet
    }
    .alert(AppLocalization.string("Discard local edits and disconnect?"), isPresented: $viewModel.showingUnsavedEditsDisconnectAlert) {
      Button(AppLocalization.string("Discard"), role: .destructive) { viewModel.forceDisconnectDiscardingEdits() }
      Button(AppLocalization.string("Cancel"), role: .cancel) { }
    } message: { Text(AppLocalization.string("Modified local files will be deleted.")) }
    .alert(AppLocalization.string("Save As New Remote File"), isPresented: Binding(
      get: { saveAsEdit != nil }, set: { if !$0 { saveAsEdit = nil } }
    )) {
      TextField(AppLocalization.string("Filename"), text: $saveAsName)
      Button(AppLocalization.string("Save")) {
        if let edit = saveAsEdit { viewModel.saveEditedFileAs(edit, name: saveAsName) }
        saveAsEdit = nil
      }
      Button(AppLocalization.string("Cancel"), role: .cancel) { saveAsEdit = nil; viewModel.cancelEditedFileUpload() }
    }
    .confirmationDialog(
      viewModel.pendingUploadDecision.map { decision in
        if case .remoteChangedConflict = decision { return AppLocalization.string("Remote File Changed") }
        if case .remoteDeletedConflict = decision { return AppLocalization.string("Remote File Deleted") }
        return AppLocalization.string("Overwrite Remote File?")
      } ?? "", isPresented: Binding(
        get: { viewModel.pendingUploadDecision != nil && saveAsEdit == nil },
        set: { if !$0 && saveAsEdit == nil { viewModel.cancelEditedFileUpload() } }
      ), titleVisibility: .visible
    ) {
      if let edit = viewModel.pendingUploadDecision?.edit {
        Button(AppLocalization.string("Save As New Remote File")) { saveAsName = edit.localURL.lastPathComponent; saveAsEdit = edit }
        if case .remoteDeletedConflict = viewModel.pendingUploadDecision {
          Button(AppLocalization.string("Upload to Original Path")) { viewModel.overwriteEditedFile(edit) }
        } else {
          Button(AppLocalization.string("Overwrite Remote"), role: .destructive) { viewModel.overwriteEditedFile(edit) }
        }
        Button(AppLocalization.string("Keep Local / Cancel"), role: .cancel) { viewModel.cancelEditedFileUpload() }
      }
    } message: {
      if case .remoteDeletedConflict = viewModel.pendingUploadDecision {
        Text(AppLocalization.string("The remote file was deleted. If another writer creates a file at the original path, the upload will stop."))
      } else {
        Text(AppLocalization.string("SFTP cannot prevent another writer from changing the remote file during upload. Overwriting may lose those changes."))
      }
    }
    .alert(AppLocalization.string("SFTP Error"), isPresented: Binding(
      get: { viewModel.remoteEdits.errorMessage != nil },
      set: { if !$0 { viewModel.remoteEdits.errorMessage = nil } }
    )) { Button(AppLocalization.string("OK"), role: .cancel) { viewModel.remoteEdits.errorMessage = nil } }
    message: { Text(viewModel.remoteEdits.errorMessage ?? "") }
    .background {
      if !embedded {
        WindowCloseGuard {
          SFTPBrowserSheet.confirmClosing(models: [viewModel], transferQueue: transferQueue)
        }
      }
    }
    .onDisappear {
      if !embedded { viewModel.disconnect() }
    }
    .onChange(of: viewModel.authMethod) { _, newMethod in
      if newMethod == .keychain && viewModel.availableCredentials.isEmpty {
        viewModel.loadCredentials()
      }
    }
    .task {
      if !embedded { viewModel.loadCredentials() }
    }
    .alert(AppLocalization.string("SFTP Error"), isPresented: Binding(
      get: { viewModel.errorMessage != nil },
      set: { if !$0 { viewModel.errorMessage = nil } }
    )) {
      Button(AppLocalization.string("OK"), role: .cancel) {
        viewModel.errorMessage = nil
      }
    } message: {
      Text(viewModel.errorMessage ?? AppLocalization.string("An unexpected error occurred."))
    }
  }

  // MARK: - Header

  private var headerBar: some View {
    HStack {
      if !embedded {
        Image(systemName: "folder.badge.gearshape")
          .font(.title2)
          .foregroundStyle(.tint)
      }

      VStack(alignment: .leading, spacing: 2) {
        Text(AppLocalization.format("SFTP: %1$@", String(describing: host.displayName)))
          .font(.headline)
        Text(embedded
          ? "\(viewModel.username)@\(host.address):\(String(viewModel.port))"
          : "\(host.address):\(String(viewModel.port))")
          .font(.caption.monospaced())
          .foregroundStyle(.secondary)
          .lineLimit(1)
          .truncationMode(.middle)
      }

      Spacer()

      if !embedded { EnvironmentBadge(environment: host.environment) }

      if viewModel.isConnected {
        if !embedded {
          PinCurrentTaskButton(hostID: host.id, directory: viewModel.currentPath)
            .disabled(!viewModel.canBrowseDirectory || !viewModel.hasLoadedDirectory || viewModel.isLoadingDirectory)
        }
        Button(AppLocalization.string("Disconnect")) {
          viewModel.requestDisconnect()
        }
        .buttonStyle(WorkspaceSecondaryButtonStyle())
      }

      if !embedded {
        Button(AppLocalization.string("Close")) { NSApp.keyWindow?.performClose(nil) }
      }
    }
    .padding(14)
  }

  // MARK: - Connection Dialog

  private var connectionForm: some View {
      Form {
        Section {
          HStack {
            EnvironmentBadge(environment: host.environment)
            Spacer()
            Text(embedded ? "\(viewModel.username)@\(host.address):\(viewModel.port)" : "\(host.address):\(viewModel.port)")
              .font(.caption.monospaced())
              .foregroundStyle(.secondary)
          }
        }

        if let challenge = viewModel.trustChallenge {
          Section(AppLocalization.string("Host Key Verification")) {
            trustChallengeBanner(challenge)
          }
        } else if let mismatch = viewModel.mismatchBlocked {
          Section(AppLocalization.string("Connection Blocked")) {
            mismatchBlockedBanner(mismatch)
          }
        } else {
          if !embedded {
            Section(AppLocalization.string("Connection")) {
              TextField(AppLocalization.string("User"), text: $viewModel.username)
                .disabled(viewModel.isConnecting)
                .accessibilityLabel(AppLocalization.string("SFTP Username"))

              TextField(AppLocalization.string("Port"), text: $viewModel.portString)
                .disabled(viewModel.isConnecting)
                .accessibilityLabel(AppLocalization.string("SFTP Port"))
            }
          }

          Section(AppLocalization.string("Authentication")) {
            Picker(AppLocalization.string("Method"), selection: $viewModel.authMethod) {
              Text(AppLocalization.string("Password")).tag(SFTPAuthMethod.password)
              Text(AppLocalization.string("Keychain Credential")).tag(SFTPAuthMethod.keychain)
              Text(AppLocalization.string("SSH Agent")).tag(SFTPAuthMethod.agent)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .disabled(viewModel.isConnecting)

            switch viewModel.authMethod {
            case .password:
              SecureField(AppLocalization.string("Password"), text: $viewModel.password)
                .disabled(viewModel.isConnecting)
                .privacySensitive()
                .accessibilityLabel(AppLocalization.string("SFTP Password"))

              Toggle(AppLocalization.string("Save to Keychain"), isOn: $viewModel.savePasswordToKeychain)
                .toggleStyle(.checkbox)
                .disabled(viewModel.isConnecting)

              if viewModel.savePasswordToKeychain {
                TextField(AppLocalization.string("Keychain Label (optional)"), text: $viewModel.passwordCredentialLabel)
                  .disabled(viewModel.isConnecting)
              }

              Text(AppLocalization.string("Stored securely in Keychain."))
                .font(.caption)
                .foregroundStyle(.secondary)

            case .keychain:
              if viewModel.availableCredentials.isEmpty {
                Text(AppLocalization.string("No credentials saved. Add one in Security → Credentials."))
                  .font(.caption)
                  .foregroundStyle(.secondary)
              } else {
                Picker(AppLocalization.string("Saved Credential"), selection: $viewModel.selectedCredentialID) {
                  Text(AppLocalization.string("Choose…")).tag(String?.none)
                  ForEach(viewModel.availableCredentials) { cred in
                    Text("\(cred.label) — \(cred.kind.localizedTitle)").tag(String?.some(cred.id))
                  }
                }
              }

              TextField(AppLocalization.string("Key File (optional)"), text: $viewModel.keyFilePath, prompt: Text("~/.ssh/id_ed25519"))
                .disabled(viewModel.isConnecting)

            case .agent:
              Label(AppLocalization.string("Using active agent from SSH_AUTH_SOCK"), systemImage: "key.fill")
                .font(.caption)
                .foregroundStyle(.secondary)
            }
          }

          if let validation = viewModel.validationError {
            Section {
              HStack(spacing: 8) {
                Image(systemName: "exclamationmark.triangle.fill")
                  .foregroundStyle(.red)
                Text(validation)
                  .font(.caption)
                  .foregroundStyle(.red)
              }
            }
          }

          Section {
            Button(viewModel.isDiagnosing ? AppLocalization.string("Diagnosing…") : AppLocalization.string("Diagnose Connection")) {
              viewModel.performDiagnostics()
            }
            .disabled(viewModel.isConnecting || viewModel.isDiagnosing)

            if viewModel.isDiagnosing || viewModel.diagnosticsReport != nil {
              SSHConnectionDiagnosticsPanel(
                isRunning: viewModel.isDiagnosing,
                report: viewModel.diagnosticsReport
              )
            }
          }
        }
      }
      .formStyle(.grouped)
  }

  private var connectButton: some View {
    Button {
      viewModel.connect()
    } label: {
      if viewModel.isConnecting {
        HStack(spacing: 6) {
          ProgressView().controlSize(.small)
          Text(AppLocalization.string("Connecting…"))
        }
      } else {
        Text(AppLocalization.string(embedded ? "Connect to SFTP" : "Connect"))
      }
    }
    .disabled(viewModel.isConnecting)
  }

  private var connectionDialog: some View {
    NavigationStack {
      connectionForm
      .navigationTitle(AppLocalization.string("Connect to SFTP"))
      .navigationSubtitle(host.displayName)
      .toolbar {
        ToolbarItem(placement: .cancellationAction) {
          Button(AppLocalization.string("Cancel")) {
            NSApp.keyWindow?.performClose(nil)
          }
          .keyboardShortcut(.cancelAction)
        }

        ToolbarItem(placement: .confirmationAction) {
          connectButton.keyboardShortcut(.defaultAction)
        }
      }
      .frame(minWidth: 460, idealWidth: 480, maxWidth: 520, minHeight: 440, idealHeight: 520)
    }
  }

  private func trustChallengeBanner(_ challenge: SSHHostTrustChallenge) -> some View {
    VStack(alignment: .leading, spacing: 12) {
      Label(AppLocalization.string("Unknown Host Key Verification"), systemImage: "shield.lefthalf.filled")
        .font(.headline)
        .foregroundStyle(.orange)

      Text(AppLocalization.format("The authenticity of host '%1$@:%2$@' cannot be established.", String(describing: challenge.host), String(describing: challenge.port)))
        .font(.subheadline)

      VStack(alignment: .leading, spacing: 4) {
        Text(AppLocalization.format(
          "Algorithm: %1$@ (%2$@)",
          challenge.presentedKey.algorithm,
          challenge.presentedKey.bitLength.map { AppLocalization.format("%1$@ bits", String($0)) } ?? AppLocalization.string("unknown")
        ))
          .font(.caption)
        Text(AppLocalization.format("Fingerprint: %1$@", String(describing: challenge.presentedKey.fingerprintSHA256)))
          .font(.caption.monospaced())
          .textSelection(.enabled)
      }

      if let art = challenge.presentedKey.visualArt {
        Text(art)
          .font(.system(.caption2, design: .monospaced))
          .padding(8)
          .background(Color(NSColor.textBackgroundColor))
          .clipShape(RoundedRectangle(cornerRadius: 4))
      }

      HStack(spacing: 12) {
        Button(AppLocalization.string("Trust & Connect")) {
          viewModel.approveTrustChallengeAndConnect()
        }
        .buttonStyle(WorkspacePrimaryButtonStyle())

        Button(AppLocalization.string("Cancel")) {
          viewModel.cancelTrust()
        }
        .buttonStyle(WorkspaceSecondaryButtonStyle())
      }
    }
    .padding(20)
    .background(Color.orange.opacity(0.1))
    .clipShape(RoundedRectangle(cornerRadius: 8))
    .frame(maxWidth: 500)
  }

  private func mismatchBlockedBanner(_ mismatch: (recorded: [SSHHostKeyRecord], presented: SSHHostKeyRecord)) -> some View {
    VStack(alignment: .leading, spacing: 12) {
      Label(AppLocalization.string("Host Key Mismatch — Connection Blocked"), systemImage: "xmark.shield.fill")
        .font(.headline)
        .foregroundStyle(.red)

      Text(AppLocalization.string("The host key presented by the server differs from the key saved in your known_hosts file. This could indicate a server re-installation or an active Man-in-the-Middle attack."))
        .font(.subheadline)

      VStack(alignment: .leading, spacing: 4) {
        Text(AppLocalization.format("Presented: %1$@", String(describing: mismatch.presented.fingerprintSHA256)))
          .font(.caption.monospaced())
          .foregroundStyle(.red)
        if let firstRec = mismatch.recorded.first {
          Text(AppLocalization.format("Recorded: %1$@", String(describing: firstRec.fingerprintSHA256)))
            .font(.caption.monospaced())
            .foregroundStyle(.secondary)
        }
      }

      Text(AppLocalization.string("To connect, you must verify the key with your server administrator and remove or rotate the old key in Security → Known Hosts."))
        .font(.caption)
        .foregroundStyle(.secondary)

      HStack {
        if !embedded {
          Button(AppLocalization.string("Close")) { NSApp.keyWindow?.performClose(nil) }
            .buttonStyle(WorkspaceSecondaryButtonStyle())
        }
        Button(AppLocalization.string("Replace Trusted Key…"), role: .destructive) {
          confirmingRotation = true
        }
        .buttonStyle(WorkspaceSecondaryButtonStyle())
      }
      .confirmationDialog(
        AppLocalization.string("Replace the trusted key for this host?"), isPresented: $confirmingRotation, titleVisibility: .visible
      ) {
        Button(AppLocalization.string("Replace Key (verified with administrator)"), role: .destructive) {
          viewModel.rotateTrustAndConnect()
        }
      } message: {
        Text(AppLocalization.format("New fingerprint: %1$@. Only continue if it matches what the server administrator gave you. This is recorded in the audit log.", String(describing: mismatch.presented.fingerprintSHA256)))
      }
    }
    .padding(20)
    .background(Color.red.opacity(0.1))
    .clipShape(RoundedRectangle(cornerRadius: 8))
    .frame(maxWidth: 520)
  }

  // MARK: - Browser Content

  private var browserContentView: some View {
    VStack(spacing: 0) {
      navigationToolbar
      if let path = viewModel.failedPinnedDirectory {
        HStack {
          Label(AppLocalization.format("Could not open the pinned folder: %1$@", path), systemImage: "folder.badge.questionmark")
          Spacer()
          Button(AppLocalization.string("Choose Folder…")) {
            pickingFolder = true
          }
        }
        .padding(.horizontal, 12)
        .padding(.bottom, 8)
        .sheet(isPresented: $pickingFolder) {
          SFTPPinnedFolderPicker(viewModel: viewModel, path: viewModel.currentPath)
        }
      }
      ForEach(viewModel.pendingRemoteEdits) { edit in
        HStack {
          Text(edit.isModified ? AppLocalization.format("%1$@ was modified locally", edit.localURL.lastPathComponent) : edit.localURL.lastPathComponent)
          Spacer()
          if edit.isModified { Button(AppLocalization.string("Upload Changes")) { viewModel.confirmUploadEditedFile(edit) } }
          Button(AppLocalization.string(edit.isModified ? "Discard" : "Close")) {
            if edit.isModified { viewModel.discardEditedFile(edit) }
            else { viewModel.closeEditedFile(edit) }
          }
            .disabled(viewModel.uploadingEditIDs.contains(edit.id))
        }.padding(12)
      }
      Divider()

      if viewModel.isLoadingDirectory && viewModel.entries.isEmpty {
        ProgressView(AppLocalization.string("Loading remote directory…"))
          .frame(maxWidth: .infinity, maxHeight: .infinity)
      } else if viewModel.failedPinnedDirectory != nil && !viewModel.hasLoadedDirectory {
        Spacer()
      } else if viewModel.entries.isEmpty {
        ContentUnavailableView(AppLocalization.string("This directory is empty"), systemImage: "folder",
          description: Text(AppLocalization.string("Upload files or create a folder to get started.")))
        .frame(maxWidth: .infinity, maxHeight: .infinity)
      } else {
        fileTable
          .overlay {
            if !viewModel.isLoadingDirectory && viewModel.filteredEntries.isEmpty {
              ContentUnavailableView(AppLocalization.string("No results"), systemImage: "line.3.horizontal.decrease.circle")
                .allowsHitTesting(false)
            }
          }
      }
    }
    .dropDestination(for: URL.self) { urls, _ in
      guard viewModel.canBrowseDirectory, viewModel.hasLoadedDirectory, !viewModel.isLoadingDirectory,
            !urls.isEmpty, urls.allSatisfy(\.isFileURL) else { return false }
      uploadFiles(urls)
      return true
    }
  }

  private var navigationToolbar: some View {
    ViewThatFits(in: .horizontal) {
      HStack(spacing: 8) {
        directoryNavigation
        Spacer(minLength: 0)
        fileActions
      }
      VStack(alignment: .leading, spacing: 8) {
        HStack(spacing: 8) { directoryNavigation }
        ScrollView(.horizontal) {
          HStack(spacing: 8) { fileActions }
        }
      }
    }
    .buttonStyle(.borderless)
    .padding(embedded ? 6 : 12)
    .modifier(WorkspaceChrome())
    .padding(embedded ? 6 : 12)
  }

  @ViewBuilder
  private var directoryNavigation: some View {
      Button(AppLocalization.string("Back"), systemImage: "chevron.left") { viewModel.navigateBack() }
      .labelStyle(.iconOnly)
      .disabled(!viewModel.canBrowseDirectory || !viewModel.canNavigateBack)
      .help(AppLocalization.string("Back"))

      Button(AppLocalization.string("Forward"), systemImage: "chevron.right") { viewModel.navigateForward() }
      .labelStyle(.iconOnly)
      .disabled(!viewModel.canBrowseDirectory || !viewModel.canNavigateForward)
      .help(AppLocalization.string("Forward"))

      Button(AppLocalization.string("Enclosing Folder"), systemImage: "arrow.up") { viewModel.navigateUp() }
      .labelStyle(.iconOnly)
      .disabled(!viewModel.canBrowseDirectory || !viewModel.canNavigateUp)
      .help(AppLocalization.string("Enclosing Folder"))

      // Breadcrumb path display
      breadcrumbBar
        .disabled(!viewModel.canBrowseDirectory)

  }

  @ViewBuilder
  private var fileActions: some View {
      TextField(AppLocalization.string("Filter"), text: $viewModel.searchQuery)
        .frame(width: embedded ? 78 : 140)
        .textFieldStyle(.roundedBorder)

      let hiddenFilesAction = AppLocalization.string(viewModel.showsHiddenFiles ? "Hide Hidden Files" : "Show Hidden Files")
      Button(hiddenFilesAction, systemImage: viewModel.showsHiddenFiles ? "eye.slash" : "eye") {
        viewModel.showsHiddenFiles.toggle()
      }
      .labelStyle(.iconOnly)
      .keyboardShortcut(".", modifiers: [.command, .shift])
      .help(hiddenFilesAction)

      Button {
        showingNewFolderDialog = true
      } label: {
        HStack(spacing: 4) {
          Image(systemName: "folder.badge.plus")
          if !embedded { Text(AppLocalization.string("New Folder")) }
        }
      }
      .accessibilityLabel(AppLocalization.string("New Folder"))
      .keyboardShortcut("n", modifiers: [.command, .shift])
      .disabled(!viewModel.canBrowseDirectory || !viewModel.hasLoadedDirectory || viewModel.isLoadingDirectory)
      .help(AppLocalization.string("Create new folder"))

      Button {
        pickAndUploadFile()
      } label: {
        HStack(spacing: 4) {
          Image(systemName: "arrow.up.doc")
          if !embedded { Text(AppLocalization.string("Upload")) }
        }
      }
      .accessibilityLabel(AppLocalization.string("Upload"))
      .disabled(!viewModel.canBrowseDirectory || !viewModel.hasLoadedDirectory || viewModel.isLoadingDirectory)
      .help(AppLocalization.string("Upload file to current folder"))

      Button(AppLocalization.string("Refresh directory"), systemImage: "arrow.clockwise") {
        viewModel.loadDirectory(path: viewModel.currentPath)
      }
      .labelStyle(.iconOnly)
      .disabled(!viewModel.canBrowseDirectory)
      .help(AppLocalization.string("Refresh directory"))
  }

  private var breadcrumbBar: some View {
    ScrollView(.horizontal) {
      HStack(spacing: 4) {
        Button("/") {
          viewModel.loadDirectory(path: "/")
        }
        .buttonStyle(.borderless)

        let segments = viewModel.currentPath.split(separator: "/").map(String.init)
        ForEach(Array(segments.enumerated()), id: \.offset) { index, segment in
          Text("/")
            .foregroundStyle(.tertiary)
          let targetPath = "/" + segments[0...index].joined(separator: "/")
          Button(segment) {
            viewModel.loadDirectory(path: targetPath)
          }
          .buttonStyle(.borderless)
          .fontWeight(index == segments.count - 1 ? .bold : .regular)
        }
      }
      .font(.callout.monospaced())
    }
  }

  private var fileTable: some View {
    Table(viewModel.filteredEntries, selection: $viewModel.selectedEntryIDs) {
      TableColumn(AppLocalization.string("Name")) { entry in
        HStack(spacing: 6) {
          Image(systemName: iconName(for: entry))
            .foregroundStyle(iconColor(for: entry))

          Text(entry.name)
            .lineLimit(1)

          if entry.isSymlink, let target = entry.symlinkTarget {
            Image(systemName: "arrow.right")
              .font(.caption)
              .foregroundStyle(.tertiary)
            Text(target)
              .font(.caption)
              .foregroundStyle(.secondary)
              .lineLimit(1)
          }
        }
        .contentShape(Rectangle())
        .modifier(SFTPDragModifier(file: viewModel.draggableFile(entry)))
        .accessibilityActions {
          if entry.isDirectory || entry.isSymlink {
            Button(AppLocalization.string("Open Folder")) {
              Task {
                await viewModel.openEntry(entry) { fileEntry in
                  pickAndDownloadFile(entry: fileEntry)
                }
              }
            }
          }
        }
        .accessibilityAddTraits((entry.isDirectory || entry.isSymlink) ? .isButton : [])
      }
      .width(min: embedded ? 130 : 240, ideal: embedded ? 190 : 320)

      TableColumn(AppLocalization.string("Size")) { entry in
        Text(entry.isDirectory ? "--" : formatByteSize(entry.size))
          .font(.caption.monospacedDigit())
          .foregroundStyle(.secondary)
      }
      .width(ideal: 90)

      TableColumn(AppLocalization.string("Permissions")) { entry in
        Text(entry.permissions)
          .font(.caption.monospaced())
          .foregroundStyle(.secondary)
      }
      .width(ideal: 110)

      TableColumn(AppLocalization.string("Modified")) { entry in
        Text(entry.modificationDateString ?? "--")
          .font(.caption)
          .foregroundStyle(.secondary)
      }
      .width(ideal: 140)
    }
    .contextMenu(forSelectionType: String.self) { selection in
      let entries = viewModel.entries(for: selection)
      if entries.count == 1, let entry = entries.first {
        if entry.isDirectory || entry.isSymlink {
          Button(AppLocalization.string("Open Folder")) {
            Task {
              await viewModel.openEntry(entry) { fileEntry in
                pickAndDownloadFile(entry: fileEntry)
              }
            }
          }
        }
        if !entry.isDirectory && !entry.isSymlink {
          Button(AppLocalization.string("Open & Edit…")) { viewModel.openAndEdit(entry) }
          if SFTPBrowserViewModel.canInspectConfig(entry) {
            Button(AppLocalization.string("Explain / Diff with AI")) { aiConfigEntry = entry }
          }
        }
        if !entry.isDirectory {
          Button(AppLocalization.string("Download…")) { pickAndDownloadFile(entry: entry) }
        }
        Button(AppLocalization.string("Permissions…")) {
          permissionsMode = SFTPBrowserViewModel.octalPermissions(from: entry.permissions)
          viewModel.permissionsTarget = entry
          showingPermissionsDialog = true
        }
        Button(AppLocalization.string("Rename…")) {
          renameText = entry.name
          viewModel.entryPendingRename = entry
          showingRenameDialog = true
        }
      }
      if !entries.isEmpty {
        Button(AppLocalization.string("Delete"), role: .destructive) {
          viewModel.entriesPendingDeletion = entries
        }
      }
    } primaryAction: { selection in
      guard let entry = viewModel.entries(for: selection).first, selection.count == 1 else { return }
      if entry.isDirectory {
        viewModel.navigateTo(entry: entry)
      } else if entry.isSymlink {
        Task {
          await viewModel.openEntry(entry) { fileEntry in
            pickAndDownloadFile(entry: fileEntry)
          }
        }
      } else {
        pickAndDownloadFile(entry: entry)
      }
    }
    .onDeleteCommand {
      viewModel.entriesPendingDeletion = viewModel.entries(for: viewModel.selectedEntryIDs)
    }
  }

  // MARK: - Actions

  private func pickAndUploadFile() {
    let panel = NSOpenPanel()
    panel.allowsMultipleSelection = true
    panel.canChooseDirectories = true
    panel.canChooseFiles = true
    if panel.runModal() == .OK { uploadFiles(panel.urls) }
  }

  private func uploadFiles(_ urls: [URL]) {
    for url in urls where url.isFileURL {
      viewModel.upload(localURL: url, queue: transferQueue)
    }
  }

  private func pickAndDownloadFile(entry: SFTPFileEntry) {
    let panel = NSOpenPanel()
    panel.allowsMultipleSelection = false
    panel.canChooseDirectories = true
    panel.canChooseFiles = false
    panel.canCreateDirectories = true
    panel.prompt = AppLocalization.string("Download Here")
    if panel.runModal() == .OK, let dirURL = panel.url {
      viewModel.download(entry: entry, localDirectoryURL: dirURL, queue: transferQueue)
    }
  }

  // MARK: - Dialogs

  private var permissionsSheet: some View {
    let valid = (try? NativeSFTPClient.validateOctalPermissions(permissionsMode)) != nil
    return VStack(alignment: .leading, spacing: 14) {
      Text(AppLocalization.string("Permissions")).font(.headline)
      if let target = viewModel.permissionsTarget {
        Text(target.name).lineLimit(1).textSelection(.enabled)
      }
      TextField(AppLocalization.string("Octal mode"), text: $permissionsMode)
        .textFieldStyle(.roundedBorder)
      if !valid {
        Text(AppLocalization.string("Enter 3 or 4 octal digits (0–7)."))
          .foregroundStyle(.red).font(.caption)
      }
      ForEach(Array(["Owner", "Group", "Others"].enumerated()), id: \.offset) { index, title in
        HStack {
          Text(AppLocalization.string(title)).frame(width: 70, alignment: .leading)
          ForEach(Array(["Read", "Write", "Execute"].enumerated()), id: \.offset) { bit, label in
            Toggle(AppLocalization.string(label), isOn: permissionBinding(group: index, bit: 4 >> bit))
              .toggleStyle(.checkbox).disabled(!valid)
          }
        }
      }
      HStack {
        Spacer()
        Button(AppLocalization.string("Cancel")) {
          showingPermissionsDialog = false
          viewModel.permissionsTarget = nil
        }.keyboardShortcut(.cancelAction)
        Button(AppLocalization.string("Apply")) {
          if let target = viewModel.permissionsTarget {
            viewModel.changePermissions(for: target, mode: permissionsMode)
          }
          showingPermissionsDialog = false
        }.keyboardShortcut(.defaultAction).disabled(!valid)
      }
    }.padding(20).frame(width: 420)
  }

  private func permissionBinding(group: Int, bit: Int) -> Binding<Bool> {
    Binding(
      get: {
        guard let mode = try? NativeSFTPClient.validateOctalPermissions(permissionsMode),
              let value = Int(mode, radix: 8) else { return false }
        return value & (bit << ((2 - group) * 3)) != 0
      },
      set: { enabled in
        guard let mode = try? NativeSFTPClient.validateOctalPermissions(permissionsMode),
              var value = Int(mode, radix: 8) else { return }
        let mask = bit << ((2 - group) * 3)
        if enabled { value |= mask } else { value &= ~mask }
        permissionsMode = String(format: mode.count == 4 ? "%04o" : "%03o", value)
      }
    )
  }

  private var renameSheet: some View {
    VStack(alignment: .leading, spacing: 14) {
      Text(AppLocalization.string("Rename Item"))
        .font(.headline)

      TextField(AppLocalization.string("New name"), text: $renameText)
        .textFieldStyle(.roundedBorder)

      HStack {
        Spacer()
        Button(AppLocalization.string("Cancel")) {
          showingRenameDialog = false
          viewModel.entryPendingRename = nil
        }
        .keyboardShortcut(.cancelAction)

        Button(AppLocalization.string("Rename")) {
          if let target = viewModel.entryPendingRename {
            viewModel.renameEntry(target, to: renameText)
          }
          showingRenameDialog = false
        }
        .keyboardShortcut(.defaultAction)
        .disabled(renameText.trimmingCharacters(in: .whitespaces).isEmpty)
      }
    }
    .padding(20)
    .frame(width: 320)
  }

  private var newFolderSheet: some View {
    VStack(alignment: .leading, spacing: 14) {
      Text(AppLocalization.string("New Remote Folder"))
        .font(.headline)

      TextField(AppLocalization.string("Folder name"), text: $newFolderName)
        .textFieldStyle(.roundedBorder)

      HStack {
        Spacer()
        Button(AppLocalization.string("Cancel")) {
          showingNewFolderDialog = false
          newFolderName = ""
        }
        .keyboardShortcut(.cancelAction)

        Button(AppLocalization.string("Create")) {
          viewModel.createFolder(name: newFolderName)
          newFolderName = ""
          showingNewFolderDialog = false
        }
        .keyboardShortcut(.defaultAction)
        .disabled(newFolderName.trimmingCharacters(in: .whitespaces).isEmpty)
      }
    }
    .padding(20)
    .frame(width: 320)
  }

  // MARK: - Formatters

  private func iconName(for entry: SFTPFileEntry) -> String {
    if entry.isDirectory { return "folder.fill" }
    if entry.isSymlink { return "link" }
    return "doc"
  }

  private func iconColor(for entry: SFTPFileEntry) -> Color {
    if entry.isDirectory { return .blue }
    if entry.isSymlink { return .purple }
    return .secondary
  }

  private func formatByteSize(_ bytes: Int64) -> String {
    let formatter = ByteCountFormatter()
    formatter.countStyle = .file
    return formatter.string(fromByteCount: bytes)
  }
}

#if DEBUG
#Preview("SFTPBrowserSheet") {
  SFTPBrowserSheet(host: PreviewFixtures.host, transferQueue: SFTPTransferQueue())
}
#endif

private struct SFTPDragModifier: ViewModifier {
  let file: SFTPDraggableRemoteFile?
  @ViewBuilder func body(content: Content) -> some View {
    if let file { content.draggable(file) }
    else { content }
  }
}

private struct SFTPConfigAISheet: View {
  @Environment(\.dismiss) private var dismiss
  let host: HostRecord
  let fileName: String
  let read: () async throws -> Data

  @State private var proposesDiff = false
  @State private var goal = ""
  @State private var payload: AISFTPConfigPayload?
  @State private var result: String?
  @State private var error: String?
  @State private var working = false
  @State private var allowCloud = false
  @State private var task: Task<Void, Never>?

  var body: some View {
    VStack(alignment: .leading, spacing: 12) {
      Text(fileName).font(.headline)
      Form {
        Picker(AppLocalization.string("Mode"), selection: $proposesDiff) {
          Text(AppLocalization.string("Explain")).tag(false)
          Text(AppLocalization.string("Propose Diff")).tag(true)
        }.pickerStyle(.segmented)
        if proposesDiff { TextField(AppLocalization.string("Change Goal"), text: $goal) }
        Button(AppLocalization.string("Preview Payload")) { prepare() }
          .disabled(proposesDiff && goal.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        if let payload {
          if payload.hadRedactions {
            Label(AppLocalization.string("Secrets redacted"), systemImage: "shield")
          }
          ScrollView { Text(payload.sanitizedPrompt).monospaced().textSelection(.enabled) }.frame(height: 130)
          if let warning = AIEnvironmentPolicy(environment: host.environment, tags: host.tags).securityWarning {
            Text(AppLocalization.string(warning)).font(.caption).foregroundStyle(.secondary)
            Toggle(AppLocalization.string("Allow cloud AI for this request"), isOn: $allowCloud)
          }
          Button(AppLocalization.string("Generate Draft")) { generate(payload) }
        }
      }.disabled(working)
      if working { ProgressView() }
      if let error { Text(error).foregroundStyle(.red) }
      if let result {
        ScrollView { Text(result).monospaced().textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
        Button(AppLocalization.string("Copy")) {
          NSPasteboard.general.clearContents()
          NSPasteboard.general.setString(result, forType: .string)
        }
      }
      Button(AppLocalization.string("Close")) { dismiss() }.keyboardShortcut(.cancelAction)
    }
    .padding()
    .frame(width: 620, height: 560)
    .onChange(of: goal) { _, _ in reset() }
    .onChange(of: proposesDiff) { _, _ in reset() }
    .onDisappear { task?.cancel() }
  }

  private func reset() {
    payload = nil
    result = nil
    error = nil
    allowCloud = false
  }

  private func prepare() {
    reset()
    working = true
    task = Task {
      defer { working = false }
      do {
        let data = try await read()
        try Task.checkCancellation()
        payload = try proposesDiff
          ? AISFTPConfigDiffService.buildDiffPayload(fileName: fileName, data: data, goal: goal)
          : AISFTPConfigDiffService.buildExplainPayload(fileName: fileName, data: data)
      } catch is CancellationError {
      } catch {
        self.error = AppLocalization.string("Could not read a regular UTF-8 file up to 64 KiB.")
      }
    }
  }

  private func generate(_ payload: AISFTPConfigPayload) {
    let policy = AIEnvironmentPolicy(environment: host.environment, tags: host.tags, allowCloudAIOnProduction: allowCloud)
    allowCloud = false
    working = true
    error = nil
    result = nil
    task = Task {
      defer { working = false }
      do {
        let response = try await generateReviewedAIPayload(payload.sanitizedPrompt, policy: policy)
        try Task.checkCancellation()
        if proposesDiff {
          let proposal = AIRedactionFilter.preview(AISFTPConfigDiffService.extractProposedFileContent(from: response))
          let diff = AISFTPConfigDiffService.computeUnifiedDiff(original: payload.redactedContent, proposed: proposal, fileName: payload.fileName)
          result = diff.isEmpty ? AppLocalization.string("No changes proposed.") : diff
        } else {
          result = AIRedactionFilter.preview(response)
        }
      } catch is CancellationError {
      } catch {
        self.error = (error as? AIReviewedPayloadError)?.errorDescription
          ?? AppLocalization.string("Could not generate a valid AI draft. Check the provider and review cloud access.")
      }
    }
  }
}


private struct SFTPPinnedFolderPicker: View {
  @Environment(\.dismiss) private var dismiss
  let viewModel: SFTPBrowserViewModel
  @State var path: String
  @State private var folders: [SFTPFileEntry] = []
  @State private var listingFailed = false
  @State private var loading = true

  var body: some View {
    VStack(alignment: .leading, spacing: 12) {
      Text(AppLocalization.string("Choose Remote Folder")).font(.headline)
      TextField(AppLocalization.string("Remote folder"), text: $path)
        .textFieldStyle(.roundedBorder)
      if loading {
        ProgressView(AppLocalization.string("Loading remote directory…"))
      } else if listingFailed {
        Text(AppLocalization.string("Enter another absolute path to browse."))
          .foregroundStyle(.secondary)
      }
      List {
        if path != "/" && path.hasPrefix("/") {
          Button(AppLocalization.string("Enclosing Folder"), systemImage: "arrow.up") {
            let parent = (path as NSString).deletingLastPathComponent
            path = parent.isEmpty ? "/" : parent
          }
        }
        ForEach(folders) { folder in
          Button(folder.name, systemImage: "folder") { path = folder.path }
        }
      }
      HStack {
        Spacer()
        Button(AppLocalization.string("Cancel"), role: .cancel) { dismiss() }
        Button(AppLocalization.string("Open")) {
          viewModel.openRecoveryDirectory(path)
          dismiss()
        }
        .keyboardShortcut(.defaultAction)
        .disabled(!path.hasPrefix("/"))
      }
    }
    .padding(16)
    .frame(width: 480, height: 380)
    .task(id: path) {
      folders = []
      listingFailed = false
      let candidate = path
      loading = candidate.hasPrefix("/")
      guard loading else { return }
      do {
        try await Task.sleep(for: .milliseconds(300))
        let loaded = try await viewModel.recoveryFolders(in: candidate)
        guard !Task.isCancelled, candidate == path else { return }
        folders = loaded
        loading = false
      } catch {
        guard !Task.isCancelled, candidate == path else { return }
        listingFailed = true
        loading = false
      }
    }
  }
}
