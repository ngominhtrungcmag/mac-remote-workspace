import Combine
import Foundation

/// Coordinates native background file uploads and downloads.
/// Bounded to a maximum of 2 concurrent operations per ADR/SRS guidance.
@MainActor
public final class SFTPTransferQueue: ObservableObject {
  @Published public private(set) var items: [SFTPTransferItem] = []

  private final class CancellationBox: @unchecked Sendable {
    private let lock = NSLock()
    private var _isCancelled = false

    var isCancelled: Bool {
      lock.lock()
      defer { lock.unlock() }
      return _isCancelled
    }

    func cancel() {
      lock.lock()
      _isCancelled = true
      lock.unlock()
    }
  }

  private let maxConcurrency = 2
  private var activeCount = 0
  private var pendingTransfers: [UUID: @Sendable () async -> Void] = [:]
  private var cancellationBoxes: [UUID: CancellationBox] = [:]

  public init() {}

  public var hasActiveTransfers: Bool {
    items.contains { item in
      if case .running = item.status { return true }
      if case .queued = item.status { return true }
      return false
    }
  }

  // MARK: - Enqueue Operations

  public func enqueueUpload(
    client: NativeSFTPClient,
    localURL: URL,
    remotePath: String,
    overwrite: Bool
  ) -> UUID {
    let id = UUID()
    let localSize = (try? FileManager.default.attributesOfItem(atPath: localURL.path)[.size] as? Int64) ?? 0

    let item = SFTPTransferItem(
      id: id,
      kind: .upload,
      sourceDescription: localURL.lastPathComponent,
      destinationDescription: remotePath,
      totalBytes: localSize,
      transferredBytes: 0,
      status: .queued
    )
    items.insert(item, at: 0)

    let box = CancellationBox()
    cancellationBoxes[id] = box

    pendingTransfers[id] = { [weak self] in
      await self?.executeUpload(
        id: id,
        client: client,
        localURL: localURL,
        remotePath: remotePath,
        overwrite: overwrite,
        isCancelled: { box.isCancelled }
      )
    }

    processNext()
    return id
  }

  public func enqueueDownload(
    client: NativeSFTPClient,
    remotePath: String,
    localDirectoryURL: URL,
    filename: String,
    overwrite: Bool,
    totalBytes: Int64 = 0
  ) -> UUID {
    let id = UUID()
    let item = SFTPTransferItem(
      id: id,
      kind: .download,
      sourceDescription: remotePath,
      destinationDescription: localDirectoryURL.appendingPathComponent(filename).path,
      totalBytes: totalBytes,
      transferredBytes: 0,
      status: .queued
    )
    items.insert(item, at: 0)

    let box = CancellationBox()
    cancellationBoxes[id] = box

    pendingTransfers[id] = { [weak self] in
      await self?.executeDownload(
        id: id,
        client: client,
        remotePath: remotePath,
        localDirectoryURL: localDirectoryURL,
        filename: filename,
        overwrite: overwrite,
        isCancelled: { box.isCancelled }
      )
    }

    processNext()
    return id
  }

  // MARK: - Cancellation & Cleanup

  public func cancelTransfer(id: UUID) {
    cancellationBoxes[id]?.cancel()
    cancellationBoxes.removeValue(forKey: id)
    pendingTransfers.removeValue(forKey: id)

    if let idx = items.firstIndex(where: { $0.id == id }) {
      items[idx].status = .cancelled
      items[idx].finishedAt = Date()
    }
  }

  public func clearFinished() {
    items.removeAll { item in
      switch item.status {
      case .completed, .cancelled, .failed: return true
      default: return false
      }
    }
  }

  #if DEBUG
  public func insertItemForTesting(_ item: SFTPTransferItem) {
    items.append(item)
  }
  #endif

  // MARK: - Queue Dispatcher

  private func processNext() {
    guard activeCount < maxConcurrency else { return }
    guard let nextPair = pendingTransfers.first else { return }

    let (id, work) = nextPair
    pendingTransfers.removeValue(forKey: id)
    activeCount += 1

    Task {
      await work()
      self.activeCount -= 1
      self.processNext()
    }
  }

  private func executeUpload(
    id: UUID,
    client: NativeSFTPClient,
    localURL: URL,
    remotePath: String,
    overwrite: Bool,
    isCancelled: @escaping @Sendable () -> Bool
  ) async {
    updateStatus(id: id, status: .running(progress: 0))

    let result: Result<Void, Error> = await Task.detached(priority: .userInitiated) {
      do {
        try client.uploadFile(
          from: localURL,
          to: remotePath,
          overwrite: overwrite,
          onProgress: { transferred, total in
            Task { @MainActor in
              let progress = total > 0 ? Double(transferred) / Double(total) : 1.0
              if let idx = self.items.firstIndex(where: { $0.id == id }) {
                self.items[idx].transferredBytes = transferred
                self.items[idx].status = .running(progress: progress)
              }
            }
          },
          isCancelled: isCancelled
        )
        return .success(())
      } catch {
        return .failure(error)
      }
    }.value

    switch result {
    case .success:
      updateStatus(id: id, status: .completed)
    case .failure(let err):
      if case SFTPError.cancelled = err {
        updateStatus(id: id, status: .cancelled)
      } else {
        updateStatus(id: id, status: .failed(err.localizedDescription))
      }
    }
  }

  private func executeDownload(
    id: UUID,
    client: NativeSFTPClient,
    remotePath: String,
    localDirectoryURL: URL,
    filename: String,
    overwrite: Bool,
    isCancelled: @escaping @Sendable () -> Bool
  ) async {
    updateStatus(id: id, status: .running(progress: 0))

    let result: Result<URL, Error> = await Task.detached(priority: .userInitiated) {
      do {
        let savedURL = try client.downloadFile(
          from: remotePath,
          to: localDirectoryURL,
          filename: filename,
          overwrite: overwrite,
          onProgress: { transferred, total in
            Task { @MainActor in
              let progress = total > 0 ? Double(transferred) / Double(total) : 1.0
              if let idx = self.items.firstIndex(where: { $0.id == id }) {
                self.items[idx].transferredBytes = transferred
                self.items[idx].status = .running(progress: progress)
              }
            }
          },
          isCancelled: isCancelled
        )
        return .success(savedURL)
      } catch {
        return .failure(error)
      }
    }.value

    switch result {
    case .success:
      updateStatus(id: id, status: .completed)
    case .failure(let err):
      if case SFTPError.cancelled = err {
        updateStatus(id: id, status: .cancelled)
      } else {
        updateStatus(id: id, status: .failed(err.localizedDescription))
      }
    }
  }

  private func updateStatus(id: UUID, status: SFTPTransferStatus) {
    if let idx = items.firstIndex(where: { $0.id == id }) {
      items[idx].status = status
      if case .completed = status {
        items[idx].finishedAt = Date()
        items[idx].transferredBytes = items[idx].totalBytes
      } else if case .failed = status {
        items[idx].finishedAt = Date()
      } else if case .cancelled = status {
        items[idx].finishedAt = Date()
      }
    }
  }
}
