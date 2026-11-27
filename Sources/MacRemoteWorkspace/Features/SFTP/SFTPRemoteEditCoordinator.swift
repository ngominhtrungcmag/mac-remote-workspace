import AppCore
import AppKit
import CryptoKit
import Foundation
import Observation

public enum SFTPRemoteUploadDecision {
  case confirmOverwrite(SFTPPendingRemoteEdit, SHA256.Digest)
  case remoteChangedConflict(SFTPPendingRemoteEdit, SHA256.Digest)
  case remoteDeletedConflict(SFTPPendingRemoteEdit)

  var edit: SFTPPendingRemoteEdit {
    switch self {
    case .confirmOverwrite(let edit, _), .remoteChangedConflict(let edit, _), .remoteDeletedConflict(let edit): edit
    }
  }
  var revision: SHA256.Digest? {
    switch self {
    case .confirmOverwrite(_, let digest), .remoteChangedConflict(_, let digest): digest
    case .remoteDeletedConflict: nil
    }
  }
}

@MainActor @Observable
final class SFTPRemoteEditCoordinator {
  private(set) var edits: [SFTPPendingRemoteEdit] = []
  var pendingUploadDecision: SFTPRemoteUploadDecision?
  private(set) var uploadingEditIDs: Set<UUID> = []
  var errorMessage: String?
  @ObservationIgnored private var sessions: [UUID: SFTPRemoteEditSession] = [:]
  @ObservationIgnored private var tasks: [UUID: Task<Void, Never>] = [:]

  func addSession(_ session: SFTPRemoteEditSession, remotePath: String, localURL: URL) throws {
    let id = UUID()
    let digest = try SFTPRemoteEditSession.digest(localURL)
    try session.watch(localURL) { [weak self] in
      Task { @MainActor in self?.refreshModified() }
    }
    session.preserveOnDeinit = true
    sessions[id] = session
    edits.append(SFTPPendingRemoteEdit(id: id, remotePath: remotePath, localURL: localURL, baselineSHA256: digest, isModified: false))
  }

  func refreshModified() {
    for index in edits.indices {
      edits[index].isModified = (try? SFTPRemoteEditSession.digest(edits[index].localURL)) != edits[index].baselineSHA256
    }
  }

  func prepare(_ edit: SFTPPendingRemoteEdit, client: NativeSFTPClient) {
    prepare(edit) { path, directory in
      try client.downloadFile(from: path, to: directory, filename: "remote", overwrite: false, isCancelled: { Task.isCancelled })
    }
  }

  func prepare(_ edit: SFTPPendingRemoteEdit, download: @escaping @Sendable (String, URL) throws -> URL) {
    guard tasks[edit.id] == nil, edits.contains(where: { $0.id == edit.id }) else { return }
    uploadingEditIDs.insert(edit.id)
    let operation = Task.detached { () throws -> SHA256.Digest in
      let temp = try SFTPRemoteEditSession()
      defer { temp.cleanup() }
      let url = try download(edit.remotePath, temp.directoryURL)
      return try SFTPRemoteEditSession.digest(url)
    }
    tasks[edit.id] = Task { [weak self] in
      do {
        let digest = try await withTaskCancellationHandler { try await operation.value } onCancel: { operation.cancel() }
        guard !Task.isCancelled, let self, self.edits.contains(where: { $0.id == edit.id }) else { return }
        self.pendingUploadDecision = digest == edit.baselineSHA256 ? .confirmOverwrite(edit, digest) : .remoteChangedConflict(edit, digest)
      } catch SFTPError.fileNotFound {
        if !Task.isCancelled, let self, self.edits.contains(where: { $0.id == edit.id }) {
          self.pendingUploadDecision = .remoteDeletedConflict(edit)
        }
      } catch { if !Task.isCancelled { self?.errorMessage = error.localizedDescription } }
      self?.tasks[edit.id] = nil
      self?.uploadingEditIDs.remove(edit.id)
    }
  }

  func commit(_ edit: SFTPPendingRemoteEdit, path: String, overwrite: Bool, client: NativeSFTPClient) {
    commit(edit, path: path, overwrite: overwrite, download: { path, directory in
      try client.downloadFile(from: path, to: directory, filename: "remote", overwrite: false, isCancelled: { Task.isCancelled })
    }) { local, remote, replace in
      try client.uploadFile(from: local, to: remote, overwrite: replace, isCancelled: { Task.isCancelled })
    }
  }

  func commit(_ edit: SFTPPendingRemoteEdit, path: String, overwrite: Bool, download: @escaping @Sendable (String, URL) throws -> URL = { _, _ in throw SFTPError.cancelled }, upload: @escaping @Sendable (URL, String, Bool) throws -> Void) {
    guard tasks[edit.id] == nil, edits.contains(where: { $0.id == edit.id }),
      !overwrite || pendingUploadDecision?.edit.id == edit.id else { return }
    let reviewedRevision = pendingUploadDecision?.revision
    let recreatingOriginal: Bool
    if case .remoteDeletedConflict = pendingUploadDecision { recreatingOriginal = overwrite && path == edit.remotePath }
    else { recreatingOriginal = false }
    let replace = overwrite && !recreatingOriginal
    pendingUploadDecision = nil
    uploadingEditIDs.insert(edit.id)
    let operation = Task.detached { () throws -> (SHA256.Digest?, SHA256.Digest?) in
      if replace {
        let temp = try SFTPRemoteEditSession()
        defer { temp.cleanup() }
        let currentRevision: SHA256.Digest?
        do { currentRevision = try SFTPRemoteEditSession.digest(download(edit.remotePath, temp.directoryURL)) }
        catch SFTPError.fileNotFound { currentRevision = nil }
        guard currentRevision == reviewedRevision else { return (nil, currentRevision) }
      }
      try Task.checkCancellation()
      let digest = try SFTPRemoteEditSession.digest(edit.localURL)
      do {
        try upload(edit.localURL, path, replace)
      } catch SFTPError.collision where recreatingOriginal {
        let temp = try SFTPRemoteEditSession()
        defer { temp.cleanup() }
        do { return (nil, try SFTPRemoteEditSession.digest(download(edit.remotePath, temp.directoryURL))) }
        catch SFTPError.fileNotFound { return (nil, nil) }
      }
      return (digest, nil)
    }
    tasks[edit.id] = Task { [weak self] in
      do {
        let (digest, currentRevision) = try await withTaskCancellationHandler { try await operation.value } onCancel: { operation.cancel() }
        guard !Task.isCancelled, let self, let index = self.edits.firstIndex(where: { $0.id == edit.id }) else { return }
        guard let digest else {
          self.pendingUploadDecision = currentRevision.map { .remoteChangedConflict(edit, $0) } ?? .remoteDeletedConflict(edit)
          self.tasks[edit.id] = nil
          self.uploadingEditIDs.remove(edit.id)
          return
        }
        if overwrite {
          self.edits[index].baselineSHA256 = digest
          self.refreshModified()
        }
      } catch { if !Task.isCancelled { self?.errorMessage = error.localizedDescription } }
      self?.tasks[edit.id] = nil
      self?.uploadingEditIDs.remove(edit.id)
    }
  }

  func closeIfUnmodified(_ edit: SFTPPendingRemoteEdit) -> Bool {
    refreshModified()
    guard let current = edits.first(where: { $0.id == edit.id }), !current.isModified else { return false }
    discard(current)
    return true
  }

  func discard(_ edit: SFTPPendingRemoteEdit) {
    tasks[edit.id]?.cancel()
    tasks[edit.id] = nil
    uploadingEditIDs.remove(edit.id)
    sessions.removeValue(forKey: edit.id)?.cleanup()
    edits.removeAll { $0.id == edit.id }
    if pendingUploadDecision?.edit.id == edit.id { pendingUploadDecision = nil }
  }

  func discardAll() {
    tasks.values.forEach { $0.cancel() }
    tasks.removeAll()
    uploadingEditIDs.removeAll()
    sessions.values.forEach { $0.cleanup() }
    sessions.removeAll()
    edits.removeAll()
    pendingUploadDecision = nil
  }

  deinit { tasks.values.forEach { $0.cancel() } }
}
