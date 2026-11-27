import CryptoKit
import Darwin
import Foundation

final class SFTPRemoteEditSession: @unchecked Sendable {
  static let maxSize = 10 * 1024 * 1024
  let directoryURL: URL
  private let lock = NSLock()
  private var watcher: DispatchSourceFileSystemObject?
  private var fileWatcher: DispatchSourceFileSystemObject?
  private var isCleanedUp = false
  var preserveOnDeinit = false

  init() throws {
    directoryURL = FileManager.default.temporaryDirectory.appendingPathComponent("mrw-sftp-edit-\(UUID().uuidString)", isDirectory: true)
    try FileManager.default.createDirectory(at: directoryURL, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
  }

  static func digest(_ url: URL) throws -> SHA256.Digest {
    let values = try url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey])
    guard values.isRegularFile == true, values.isSymbolicLink != true,
          let size = values.fileSize, size <= maxSize else {
      throw CocoaError(.fileReadUnsupportedScheme)
    }
    let data = try Data(contentsOf: url)
    guard data.count <= maxSize else { throw CocoaError(.fileReadTooLarge) }
    return SHA256.hash(data: data)
  }

  func watch(_ url: URL, onChange: @escaping @Sendable () -> Void) throws {
    lock.lock()
    defer { lock.unlock() }
    guard !isCleanedUp else { throw POSIXError(.ENOENT) }
    let descriptor = open(directoryURL.path, O_EVTONLY)
    guard descriptor >= 0 else { throw POSIXError(.EIO) }
    do { try watchFile(url, onChange: onChange) }
    catch { close(descriptor); throw error }
    let source = DispatchSource.makeFileSystemObjectSource(fileDescriptor: descriptor, eventMask: [.write, .rename, .delete], queue: .global(qos: .utility))
    source.setEventHandler { [weak self] in
      guard let self else { return }
      self.lock.lock()
      if !self.isCleanedUp {
        // Atomic saves replace the inode; attach to the new file before its next in-place edit.
        try? self.watchFile(url, onChange: onChange)
      }
      self.lock.unlock()
      onChange()
    }
    source.setCancelHandler { close(descriptor) }
    watcher?.cancel()
    watcher = source
    source.resume()
  }

  // Caller holds lock so cleanup cannot race with descriptor replacement.
  private func watchFile(_ url: URL, onChange: @escaping @Sendable () -> Void) throws {
    let descriptor = open(url.path, O_EVTONLY | O_NOFOLLOW)
    guard descriptor >= 0 else { throw POSIXError(.EIO) }
    let source = DispatchSource.makeFileSystemObjectSource(fileDescriptor: descriptor,
      eventMask: [.write, .extend, .attrib, .rename, .delete], queue: .global(qos: .utility))
    source.setEventHandler(handler: onChange)
    source.setCancelHandler { close(descriptor) }
    fileWatcher?.cancel()
    fileWatcher = source
    source.resume()
  }

  func cleanup() {
    lock.lock()
    defer { lock.unlock() }
    isCleanedUp = true
    watcher?.cancel()
    watcher = nil
    fileWatcher?.cancel()
    fileWatcher = nil
    try? FileManager.default.removeItem(at: directoryURL)
  }

  deinit { if !preserveOnDeinit { cleanup() } }
}
