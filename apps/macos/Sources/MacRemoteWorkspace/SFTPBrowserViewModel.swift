import AppCore
import Combine
import Foundation
import SwiftUI

public enum SFTPAuthMethod: String, CaseIterable, Identifiable, Sendable {
  case agent = "SSH Agent"
  case keychain = "Keychain Credential"

  public var id: Self { self }
}

@MainActor
public final class SFTPBrowserViewModel: ObservableObject {
  public let host: HostRecord

  @Published public var username: String
  @Published public var portString: String
  @Published public var authMethod: SFTPAuthMethod = .agent
  @Published public var selectedCredentialID: String? = nil
  @Published public var availableCredentials: [CredentialRefRecord] = []
  @Published public var privateKeyFileURL: URL? = nil

  // Connection & Trust State
  @Published public private(set) var isConnected: Bool = false
  @Published public private(set) var isConnecting: Bool = false
  @Published public private(set) var trustChallenge: SSHHostTrustChallenge? = nil
  @Published public private(set) var mismatchBlocked: (recorded: [SSHHostKeyRecord], presented: SSHHostKeyRecord)? = nil
  @Published public var errorMessage: String? = nil

  // Browsing State
  @Published public private(set) var currentPath: String = "/"
  @Published public private(set) var entries: [SFTPFileEntry] = []
  @Published public private(set) var isLoadingDirectory: Bool = false
  @Published public var searchQuery: String = ""
  @Published public var selectedEntryID: String? = nil

  public var selectedEntry: SFTPFileEntry? {
    guard let id = selectedEntryID else { return nil }
    return entries.first { $0.id == id }
  }

  // Navigation History
  @Published public private(set) var history: [String] = ["/"]
  @Published public private(set) var historyIndex: Int = 0

  // Action targets
  @Published public var entryPendingDeletion: SFTPFileEntry? = nil
  @Published public var entryPendingRename: SFTPFileEntry? = nil
  @Published public var newFolderName: String = ""
  @Published public var isShowingNewFolderSheet: Bool = false

  private var sftpClient: NativeSFTPClient?
  private let trustService: NativeSSHHostTrustService
  private var credentialRepository: SQLiteHostRepository?

  public init(
    host: HostRecord,
    trustService: NativeSSHHostTrustService = NativeSSHHostTrustService(knownHostsFileURL: NativeSSHHostTrustService.defaultKnownHostsURL, audit: NativeSSHHostTrustService.appAuditSink),
    credentialRepository: SQLiteHostRepository? = nil
  ) {
    self.host = host
    self.trustService = trustService
    self.credentialRepository = credentialRepository
    self.username = NSUserName()
    self.portString = "22"
    self.loadCredentials()
  }

  public func loadCredentials() {
    do {
      let repo = try credentialRepository ?? SQLiteHostRepository.openApplicationRepository()
      self.credentialRepository = repo
      self.availableCredentials = try repo.listCredentialRefs()
      if selectedCredentialID == nil {
        selectedCredentialID = availableCredentials.first?.id
      }
    } catch {
      self.availableCredentials = []
    }
  }

  public var port: Int {
    Int(portString) ?? 22
  }

  public var filteredEntries: [SFTPFileEntry] {
    let q = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    guard !q.isEmpty else { return entries }
    return entries.filter { $0.name.lowercased().contains(q) }
  }

  public var canNavigateUp: Bool {
    currentPath != "/" && !currentPath.isEmpty
  }

  public var canNavigateBack: Bool {
    historyIndex > 0
  }

  public var canNavigateForward: Bool {
    historyIndex < history.count - 1
  }

  // MARK: - Connection & Trust Flow

  public func connect() {
    guard !isConnecting else { return }
    isConnecting = true
    errorMessage = nil
    trustChallenge = nil
    mismatchBlocked = nil

    let targetHost = host.address
    let targetPort = port

    Task.detached(priority: .userInitiated) { [trustService] in
      do {
        let status = try trustService.evaluateEndpoint(host: targetHost, port: targetPort)
        await MainActor.run {
          switch status {
          case .trusted:
            self.proceedWithSFTPConnection()
          case .unknown(let challenge):
            self.isConnecting = false
            self.trustChallenge = challenge
          case .mismatch(let recorded, let presented):
            self.isConnecting = false
            self.mismatchBlocked = (recorded: recorded, presented: presented)
          }
        }
      } catch {
        await MainActor.run {
          self.isConnecting = false
          self.errorMessage = error.localizedDescription
        }
      }
    }
  }

  public func approveTrustChallengeAndConnect() {
    guard let challenge = trustChallenge else { return }
    isConnecting = true

    Task.detached(priority: .userInitiated) { [trustService] in
      do {
        try trustService.approveChallenge(challenge, expectedHost: challenge.host, expectedPort: challenge.port)
        await MainActor.run {
          self.trustChallenge = nil
          self.proceedWithSFTPConnection()
        }
      } catch {
        await MainActor.run {
          self.isConnecting = false
          self.errorMessage = "Failed to trust host key: \(error.localizedDescription)"
        }
      }
    }
  }

  /// Explicit, user-confirmed replacement of the recorded key after a mismatch (audited as ssh.hostkey.rotated).
  public func rotateTrustAndConnect() {
    guard let mismatch = mismatchBlocked else { return }
    let challenge = SSHHostTrustChallenge(host: host.address, port: port, presentedKey: mismatch.presented)
    isConnecting = true
    Task.detached(priority: .userInitiated) { [trustService] in
      do {
        try trustService.rotateKnownHostKey(challenge, expectedHost: challenge.host, expectedPort: challenge.port)
        await MainActor.run {
          self.mismatchBlocked = nil
          self.proceedWithSFTPConnection()
        }
      } catch {
        await MainActor.run {
          self.isConnecting = false
          self.errorMessage = "Failed to rotate host key: \(error.localizedDescription)"
        }
      }
    }
  }

  public func cancelTrust() {
    trustChallenge = nil
    isConnecting = false
  }

  private func proceedWithSFTPConnection() {
    do {
      let auth = try buildAuthentication()
      let config = NativeSSHConfiguration(
        host: host.address,
        port: port,
        username: username,
        knownHostsFileURL: trustService.knownHostsFileURL,
        authentication: auth
      )
      let client = try NativeSFTPClient(configuration: config)
      self.sftpClient = client
      self.isConnected = true
      self.isConnecting = false
      loadDirectory(path: currentPath)
    } catch {
      self.isConnecting = false
      self.errorMessage = error.localizedDescription
    }
  }

  private func buildAuthentication() throws -> NativeSSHAuthentication {
    switch authMethod {
    case .agent:
      guard let sock = ProcessInfo.processInfo.environment["SSH_AUTH_SOCK"], !sock.isEmpty,
            FileManager.default.fileExists(atPath: sock) else {
        throw NativeSSHError.missingAgentSocket("No active SSH agent found (SSH_AUTH_SOCK missing or invalid).")
      }
      return .agent(socketURL: URL(fileURLWithPath: sock))

    case .keychain:
      guard let id = selectedCredentialID,
            let cred = availableCredentials.first(where: { $0.id == id }),
            let reference = KeychainCredentialReference.decode(cred.keychainItemID) else {
        throw NativeSSHError.invalidAskpassReference
      }
      return .keychainAskpass(
        service: reference.service,
        account: reference.account,
        identityFile: privateKeyFileURL
      )
    }
  }

  // MARK: - Directory Navigation

  public func loadDirectory(path: String) {
    guard let client = sftpClient else { return }
    isLoadingDirectory = true
    errorMessage = nil

    Task.detached(priority: .userInitiated) {
      do {
        let loaded = try client.listDirectory(at: path)
        await MainActor.run {
          self.currentPath = path
          self.entries = loaded
          self.isLoadingDirectory = false
          self.selectedEntryID = nil
        }
      } catch {
        await MainActor.run {
          self.isLoadingDirectory = false
          self.errorMessage = error.localizedDescription
        }
      }
    }
  }

  public func navigateTo(entry: SFTPFileEntry) {
    if entry.isDirectory {
      let newPath = entry.path
      if historyIndex < history.count - 1 {
        history.removeSubrange((historyIndex + 1)...)
      }
      history.append(newPath)
      historyIndex = history.count - 1
      loadDirectory(path: newPath)
    }
  }

  public func navigateUp() {
    guard canNavigateUp else { return }
    let parent = (currentPath as NSString).deletingLastPathComponent
    let cleanParent = parent.isEmpty ? "/" : parent
    history.append(cleanParent)
    historyIndex = history.count - 1
    loadDirectory(path: cleanParent)
  }

  public func navigateBack() {
    guard canNavigateBack else { return }
    historyIndex -= 1
    loadDirectory(path: history[historyIndex])
  }

  public func navigateForward() {
    guard canNavigateForward else { return }
    historyIndex += 1
    loadDirectory(path: history[historyIndex])
  }

  // MARK: - File Operations (FR-011)

  public func createFolder(name: String) {
    let cleanName = name.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !cleanName.isEmpty, let client = sftpClient else { return }
    let target = currentPath == "/" ? "/\(cleanName)" : "\(currentPath)/\(cleanName)"

    Task.detached(priority: .userInitiated) {
      do {
        try client.createDirectory(at: target)
        await MainActor.run {
          self.loadDirectory(path: self.currentPath)
        }
      } catch {
        await MainActor.run {
          self.errorMessage = error.localizedDescription
        }
      }
    }
  }

  public func deleteEntry(_ entry: SFTPFileEntry) {
    // FR-011: delete only runs for the entry the user explicitly confirmed.
    guard let client = sftpClient, entryPendingDeletion?.id == entry.id else { return }
    let target = entry.path

    Task.detached(priority: .userInitiated) {
      do {
        if entry.isDirectory {
          try client.deleteDirectory(at: target)
        } else {
          try client.deleteFile(at: target)
        }
        await MainActor.run {
          self.entryPendingDeletion = nil
          self.loadDirectory(path: self.currentPath)
        }
      } catch {
        await MainActor.run {
          self.entryPendingDeletion = nil
          self.errorMessage = error.localizedDescription
        }
      }
    }
  }

  public func renameEntry(_ entry: SFTPFileEntry, to newName: String) {
    guard let client = sftpClient else { return }
    let target: String
    do {
      target = try NativeSFTPClient.renameTarget(for: entry.path, newName: newName)
    } catch {
      entryPendingRename = nil
      errorMessage = error.localizedDescription
      return
    }

    Task.detached(priority: .userInitiated) {
      do {
        try client.rename(from: entry.path, to: target)
        await MainActor.run {
          self.entryPendingRename = nil
          self.loadDirectory(path: self.currentPath)
        }
      } catch {
        await MainActor.run {
          self.entryPendingRename = nil
          self.errorMessage = error.localizedDescription
        }
      }
    }
  }

  // MARK: - Queue Transfers (FR-010)

  public func upload(localURL: URL, queue: SFTPTransferQueue) {
    guard let client = sftpClient else { return }
    let remoteTarget = currentPath == "/" ? "/\(localURL.lastPathComponent)" : "\(currentPath)/\(localURL.lastPathComponent)"
    _ = queue.enqueueUpload(client: client, localURL: localURL, remotePath: remoteTarget, overwrite: false)
  }

  public func download(entry: SFTPFileEntry, localDirectoryURL: URL, queue: SFTPTransferQueue) {
    guard let client = sftpClient else { return }
    _ = queue.enqueueDownload(
      client: client,
      remotePath: entry.path,
      localDirectoryURL: localDirectoryURL,
      filename: entry.name,
      overwrite: false,
      totalBytes: entry.size
    )
  }
}
