import AppCore
import SwiftUI

public struct SFTPBrowserSheet: View {
  let host: HostRecord
  @ObservedObject var transferQueue: SFTPTransferQueue
  @StateObject private var viewModel: SFTPBrowserViewModel
  @Environment(\.dismiss) private var dismiss

  @State private var renameText: String = ""
  @State private var confirmingRotation = false
  @State private var showingRenameDialog: Bool = false
  @State private var showingNewFolderDialog: Bool = false
  @State private var newFolderName: String = ""

  public init(host: HostRecord, transferQueue: SFTPTransferQueue) {
    self.host = host
    self.transferQueue = transferQueue
    _viewModel = StateObject(wrappedValue: SFTPBrowserViewModel(host: host))
  }

  public var body: some View {
    VStack(spacing: 0) {
      headerBar
      Divider()

      if !viewModel.isConnected {
        connectionSetupView
      } else {
        browserContentView
      }
    }
    .frame(minWidth: 850, minHeight: 550)
    .confirmationDialog(
      "Delete remote item?",
      isPresented: Binding(
        get: { viewModel.entryPendingDeletion != nil },
        set: { if !$0 { viewModel.entryPendingDeletion = nil } }
      ),
      titleVisibility: .visible
    ) {
      if let target = viewModel.entryPendingDeletion {
        Button("Delete", role: .destructive) {
          viewModel.deleteEntry(target)
        }
      }
      Button("Cancel", role: .cancel) {
        viewModel.entryPendingDeletion = nil
      }
    } message: {
      if let target = viewModel.entryPendingDeletion {
        Text(NativeSFTPClient.deleteConfirmationMessage(for: target))
      }
    }
    .sheet(isPresented: $showingRenameDialog) {
      renameSheet
    }
    .sheet(isPresented: $showingNewFolderDialog) {
      newFolderSheet
    }
    .alert("SFTP Error", isPresented: Binding(
      get: { viewModel.errorMessage != nil },
      set: { if !$0 { viewModel.errorMessage = nil } }
    )) {
      Button("OK", role: .cancel) {
        viewModel.errorMessage = nil
      }
    } message: {
      Text(viewModel.errorMessage ?? "An unexpected error occurred.")
    }
  }

  // MARK: - Header

  private var headerBar: some View {
    HStack {
      Image(systemName: "folder.badge.gearshape")
        .font(.title2)
        .foregroundStyle(.tint)

      VStack(alignment: .leading, spacing: 2) {
        Text("SFTP: \(host.displayName)")
          .font(.headline)
        Text("\(host.address):\(viewModel.port)")
          .font(.caption.monospaced())
          .foregroundStyle(.secondary)
      }

      Spacer()

      EnvironmentBadge(environment: host.environment)

      Button("Close") {
        dismiss()
      }
      .keyboardShortcut(.cancelAction)
    }
    .padding(14)
  }

  // MARK: - Connection Setup

  private var connectionSetupView: some View {
    VStack(spacing: 20) {
      Spacer()

      if let challenge = viewModel.trustChallenge {
        trustChallengeBanner(challenge)
      } else if let mismatch = viewModel.mismatchBlocked {
        mismatchBlockedBanner(mismatch)
      } else {
        VStack(spacing: 16) {
          Text("Connect to SFTP")
            .font(.title2.weight(.semibold))

          Form {
            TextField("User", text: $viewModel.username)
              .frame(width: 260)
            TextField("Port", text: $viewModel.portString)
              .frame(width: 100)

            Picker("Authentication", selection: $viewModel.authMethod) {
              ForEach(SFTPAuthMethod.allCases) { method in
                Text(method.rawValue).tag(method)
              }
            }
            .pickerStyle(.radioGroup)

            if viewModel.authMethod == .keychain {
              if viewModel.availableCredentials.isEmpty {
                Text("No credentials saved. Add one in Security → Credentials.")
                  .font(.caption)
                  .foregroundStyle(.secondary)
              } else {
                Picker("Credential", selection: $viewModel.selectedCredentialID) {
                  ForEach(viewModel.availableCredentials) { cred in
                    Text(cred.label).tag(String?.some(cred.id))
                  }
                }
              }
            }
          }
          .padding()

          Button {
            viewModel.connect()
          } label: {
            if viewModel.isConnecting {
              ProgressView()
                .controlSize(.small)
                .padding(.horizontal, 10)
            } else {
              Text("Connect SFTP")
                .frame(minWidth: 120)
            }
          }
          .buttonStyle(.borderedProminent)
          .controlSize(.large)
          .disabled(viewModel.isConnecting)
        }
        .frame(maxWidth: 420)
      }

      Spacer()
    }
  }

  private func trustChallengeBanner(_ challenge: SSHHostTrustChallenge) -> some View {
    VStack(alignment: .leading, spacing: 12) {
      Label("Unknown Host Key Verification", systemImage: "shield.lefthalf.filled")
        .font(.headline)
        .foregroundStyle(.orange)

      Text("The authenticity of host '\(challenge.host):\(challenge.port)' cannot be established.")
        .font(.subheadline)

      VStack(alignment: .leading, spacing: 4) {
        Text("Algorithm: \(challenge.presentedKey.algorithm) (\(challenge.presentedKey.bitLength.map { "\($0) bits" } ?? "unknown"))")
          .font(.caption)
        Text("Fingerprint: \(challenge.presentedKey.fingerprintSHA256)")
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
        Button("Trust & Connect") {
          viewModel.approveTrustChallengeAndConnect()
        }
        .buttonStyle(.borderedProminent)

        Button("Cancel") {
          viewModel.cancelTrust()
        }
        .buttonStyle(.bordered)
      }
    }
    .padding(20)
    .background(Color.orange.opacity(0.1))
    .clipShape(RoundedRectangle(cornerRadius: 8))
    .frame(maxWidth: 500)
  }

  private func mismatchBlockedBanner(_ mismatch: (recorded: [SSHHostKeyRecord], presented: SSHHostKeyRecord)) -> some View {
    VStack(alignment: .leading, spacing: 12) {
      Label("Host Key Mismatch — Connection Blocked", systemImage: "xmark.shield.fill")
        .font(.headline)
        .foregroundStyle(.red)

      Text("The host key presented by the server differs from the key saved in your known_hosts file. This could indicate a server re-installation or an active Man-in-the-Middle attack.")
        .font(.subheadline)

      VStack(alignment: .leading, spacing: 4) {
        Text("Presented: \(mismatch.presented.fingerprintSHA256)")
          .font(.caption.monospaced())
          .foregroundStyle(.red)
        if let firstRec = mismatch.recorded.first {
          Text("Recorded: \(firstRec.fingerprintSHA256)")
            .font(.caption.monospaced())
            .foregroundStyle(.secondary)
        }
      }

      Text("To connect, you must verify the key with your server administrator and remove or rotate the old key in Security → Known Hosts.")
        .font(.caption)
        .foregroundStyle(.secondary)

      HStack {
        Button("Close") {
          dismiss()
        }
        .buttonStyle(.bordered)
        Button("Replace Trusted Key…", role: .destructive) {
          confirmingRotation = true
        }
        .buttonStyle(.bordered)
      }
      .confirmationDialog(
        "Replace the trusted key for this host?", isPresented: $confirmingRotation, titleVisibility: .visible
      ) {
        Button("Replace Key (verified with administrator)", role: .destructive) {
          viewModel.rotateTrustAndConnect()
        }
      } message: {
        Text("New fingerprint: \(mismatch.presented.fingerprintSHA256). Only continue if it matches what the server administrator gave you. This is recorded in the audit log.")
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
      Divider()

      if viewModel.isLoadingDirectory && viewModel.entries.isEmpty {
        ProgressView("Loading remote directory…")
          .frame(maxWidth: .infinity, maxHeight: .infinity)
      } else if viewModel.entries.isEmpty {
        VStack(spacing: 10) {
          Image(systemName: "folder")
            .font(.system(size: 36))
            .foregroundStyle(.secondary)
          Text("This directory is empty.")
            .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
      } else {
        fileTable
      }
    }
  }

  private var navigationToolbar: some View {
    HStack(spacing: 8) {
      Button(action: { viewModel.navigateBack() }) {
        Image(systemName: "chevron.left")
      }
      .disabled(!viewModel.canNavigateBack)
      .help("Back")

      Button(action: { viewModel.navigateForward() }) {
        Image(systemName: "chevron.right")
      }
      .disabled(!viewModel.canNavigateForward)
      .help("Forward")

      Button(action: { viewModel.navigateUp() }) {
        Image(systemName: "arrow.up")
      }
      .disabled(!viewModel.canNavigateUp)
      .help("Enclosing Folder")

      // Breadcrumb path display
      breadcrumbBar

      Spacer()

      TextField("Filter", text: $viewModel.searchQuery)
        .frame(width: 140)
        .textFieldStyle(.roundedBorder)

      Button {
        showingNewFolderDialog = true
      } label: {
        Label("New Folder", systemImage: "folder.badge.plus")
      }
      .help("Create new folder")

      Button {
        pickAndUploadFile()
      } label: {
        Label("Upload", systemImage: "arrow.up.doc")
      }
      .help("Upload file to current folder")

      Button {
        viewModel.loadDirectory(path: viewModel.currentPath)
      } label: {
        Image(systemName: "arrow.clockwise")
      }
      .help("Refresh directory")
    }
    .padding(.horizontal, 12)
    .padding(.vertical, 8)
  }

  private var breadcrumbBar: some View {
    ScrollView(.horizontal, showsIndicators: false) {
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
    Table(viewModel.filteredEntries, selection: $viewModel.selectedEntryID) {
      TableColumn("Name") { entry in
        HStack(spacing: 6) {
          Image(systemName: iconName(for: entry))
            .foregroundStyle(iconColor(for: entry))

          Text(entry.name)
            .lineLimit(1)

          if entry.isSymlink, let target = entry.symlinkTarget {
            Image(systemName: "arrow.right")
              .font(.caption2)
              .foregroundStyle(.tertiary)
            Text(target)
              .font(.caption)
              .foregroundStyle(.secondary)
              .lineLimit(1)
          }
        }
        .contentShape(Rectangle())
        .onTapGesture(count: 2) {
          if entry.isDirectory {
            viewModel.navigateTo(entry: entry)
          }
        }
        .contextMenu {
          if !entry.isDirectory {
            Button("Download…") {
              pickAndDownloadFile(entry: entry)
            }
          }
          Button("Rename…") {
            renameText = entry.name
            viewModel.entryPendingRename = entry
            showingRenameDialog = true
          }
          Button("Delete", role: .destructive) {
            viewModel.entryPendingDeletion = entry
          }
        }
      }
      .width(min: 240, ideal: 320)

      TableColumn("Size") { entry in
        Text(entry.isDirectory ? "--" : formatByteSize(entry.size))
          .font(.caption.monospacedDigit())
          .foregroundStyle(.secondary)
      }
      .width(ideal: 90)

      TableColumn("Permissions") { entry in
        Text(entry.permissions)
          .font(.caption.monospaced())
          .foregroundStyle(.secondary)
      }
      .width(ideal: 110)

      TableColumn("Modified") { entry in
        Text(entry.modificationDateString ?? "--")
          .font(.caption)
          .foregroundStyle(.secondary)
      }
      .width(ideal: 140)
    }
  }

  // MARK: - Actions

  private func pickAndUploadFile() {
    let panel = NSOpenPanel()
    panel.allowsMultipleSelection = false
    panel.canChooseDirectories = false
    panel.canChooseFiles = true
    if panel.runModal() == .OK, let url = panel.url {
      viewModel.upload(localURL: url, queue: transferQueue)
    }
  }

  private func pickAndDownloadFile(entry: SFTPFileEntry) {
    let panel = NSOpenPanel()
    panel.allowsMultipleSelection = false
    panel.canChooseDirectories = true
    panel.canChooseFiles = false
    panel.canCreateDirectories = true
    panel.prompt = "Download Here"
    if panel.runModal() == .OK, let dirURL = panel.url {
      viewModel.download(entry: entry, localDirectoryURL: dirURL, queue: transferQueue)
    }
  }

  // MARK: - Dialogs

  private var renameSheet: some View {
    VStack(alignment: .leading, spacing: 14) {
      Text("Rename Item")
        .font(.headline)

      TextField("New name", text: $renameText)
        .textFieldStyle(.roundedBorder)

      HStack {
        Spacer()
        Button("Cancel") {
          showingRenameDialog = false
          viewModel.entryPendingRename = nil
        }
        .keyboardShortcut(.cancelAction)

        Button("Rename") {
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
      Text("New Remote Folder")
        .font(.headline)

      TextField("Folder name", text: $newFolderName)
        .textFieldStyle(.roundedBorder)

      HStack {
        Spacer()
        Button("Cancel") {
          showingNewFolderDialog = false
          newFolderName = ""
        }
        .keyboardShortcut(.cancelAction)

        Button("Create") {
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
