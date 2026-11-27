import Darwin
import Foundation
import os
import Testing
@testable import AppCore

struct MCPSocketServerTests {
  @Test func ownerOnlyEndpointAndSafeCleanup() throws {
    let fixture = Fixture()
    defer { fixture.cleanUp() }
    try fixture.server.start()
    for (path, mode) in [(fixture.directory.path, 0o700), (fixture.path, 0o600)] {
      var info = stat()
      #expect(lstat(path, &info) == 0)
      #expect(Int(info.st_mode) & 0o777 == mode)
      #expect(info.st_uid == getuid())
    }
    let second = MCPSocketServer(socketPath: fixture.path)
    #expect(throws: MCPSocketServer.SocketError.self) { try second.start() }
    fixture.server.stop()
    #expect(symlink("missing", fixture.path) == 0)
    #expect(throws: MCPSocketServer.SocketError.self) { try fixture.server.start() }
    var info = stat()
    #expect(lstat(fixture.path, &info) == 0)
    #expect(info.st_mode & S_IFMT == S_IFLNK)
    #expect(unlink(fixture.path) == 0)
    try Data("keep".utf8).write(to: URL(fileURLWithPath: fixture.path))
    #expect(throws: MCPSocketServer.SocketError.self) { try fixture.server.start() }
    #expect(try Data(contentsOf: URL(fileURLWithPath: fixture.path)) == Data("keep".utf8))
  }

  @Test func rejectsExistingDirectoryWithBroaderPermissions() throws {
    let fixture = Fixture()
    defer { fixture.cleanUp() }
    try #require(mkdir(fixture.directory.path, 0o700) == 0)
    try #require(chmod(fixture.directory.path, 0o755) == 0)
    do {
      try fixture.server.start()
      Issue.record("Accepted an existing 0755 directory")
    } catch MCPSocketServer.SocketError.unsafeDirectory {}
    var info = stat()
    try #require(lstat(fixture.directory.path, &info) == 0)
    #expect(info.st_mode & 0o777 == 0o755)
  }

  @Test func parentReplacementAfterBindOnlyCleansUpOriginalEndpoint() throws {
    let fixture = Fixture()
    let parent = fixture.directory
    let moved = parent.appendingPathExtension("moved")
    let replacement = URL(fileURLWithPath: fixture.path)
    let sentinel = Data("keep".utf8)
    defer {
      fixture.cleanUp()
      try? FileManager.default.removeItem(at: moved)
    }
    fixture.server.afterBindHook = {
      var info = stat()
      try #require(lstat(replacement.path, &info) == 0)
      try #require(info.st_mode & S_IFMT == S_IFSOCK)
      try FileManager.default.moveItem(at: parent, to: moved)
      try #require(mkdir(parent.path, 0o700) == 0)
      try sentinel.write(to: replacement)
    }
    do {
      try fixture.server.start()
      Issue.record("Accepted a replacement socket directory")
    } catch MCPSocketServer.SocketError.unsafeDirectory {}
    #expect(try Data(contentsOf: replacement) == sentinel)
    var info = stat()
    #expect(lstat(moved.appendingPathComponent(replacement.lastPathComponent).path, &info) == -1)
    #expect(errno == ENOENT)
  }

  @Test func stopRemovesSocketFromRenamedDirectoryAndReleasesLock() throws {
    let fixture = Fixture()
    let moved = fixture.directory.appendingPathExtension("moved")
    defer {
      fixture.cleanUp()
      try? FileManager.default.removeItem(at: moved)
    }
    try fixture.server.start()
    try FileManager.default.moveItem(at: fixture.directory, to: moved)
    let directory = open(moved.path, O_RDONLY | O_DIRECTORY | O_CLOEXEC)
    try #require(directory >= 0)
    defer { close(directory) }
    #expect(flock(directory, LOCK_EX | LOCK_NB) == -1)
    #expect(errno == EWOULDBLOCK)

    fixture.server.stop()

    var info = stat()
    #expect(fstatat(directory, "mcp.sock", &info, AT_SYMLINK_NOFOLLOW) == -1)
    #expect(errno == ENOENT)
    #expect(flock(directory, LOCK_EX | LOCK_NB) == 0)
  }

  @Test func failedAttributionNeverAttaches() throws {
    let fixture = Fixture(authenticator: Peer(path: nil))
    defer { fixture.cleanUp() }
    try fixture.server.start()
    let fd = try fixture.connect()
    defer { close(fd) }
    try Self.awaitEOF(fd)
    #expect(fixture.events.withLock { $0.connected.isEmpty && $0.lines.isEmpty })
  }

  @Test func darwinAttributesCurrentProcess() throws {
    let executable = URL(fileURLWithPath: CommandLine.arguments[0]).standardizedFileURL
    let identity = try #require(DarwinMCPPeerAuthenticator.signingIdentity(at: executable))
    let fixture = Fixture(authenticator: DarwinMCPPeerAuthenticator(expectedHelperURL: executable))
    defer { fixture.cleanUp() }
    try fixture.server.start()
    let fd = try fixture.connect()
    defer { close(fd) }
    try Self.eventually { fixture.events.withLock { !$0.peers.isEmpty } }
    let peer = try #require(fixture.events.withLock { $0.peers.first })
    #expect(peer.executablePath.hasPrefix("/"))
    #expect(peer.isVerifiedHelper)
    #expect(peer.peerCDHash == identity.cdhash)
  }

  @Test func darwinRejectsDifferentPinnedCodeIdentity() throws {
    let fixture = Fixture(authenticator: DarwinMCPPeerAuthenticator(
      expectedHelperURL: URL(fileURLWithPath: "/usr/bin/true")
    ))
    defer { fixture.cleanUp() }
    try fixture.server.start()
    let fd = try fixture.connect()
    defer { close(fd) }
    try Self.awaitEOF(fd)
    #expect(fixture.events.withLock { $0.connected.isEmpty })
  }

  @Test func darwinRejectsConnectionsWithoutPinnedCodeIdentity() throws {
    let fixture = Fixture(authenticator: DarwinMCPPeerAuthenticator(expectedHelperURL: nil))
    defer { fixture.cleanUp() }
    try fixture.server.start()
    let fd = try fixture.connect()
    defer { close(fd) }
    try Self.awaitEOF(fd)
    #expect(fixture.events.withLock { $0.connected.isEmpty })
  }

  @Test func connectionCapsAndCleanup() throws {
    let fixture = Fixture()
    defer { fixture.cleanUp() }
    try fixture.server.start()
    var clients: [Int32] = []
    defer { clients.forEach { _ = close($0) } }

    for _ in 0..<2 { clients.append(try fixture.connect()) }
    let third = try fixture.connect()
    defer { close(third) }
    try Self.awaitEOF(third)
    #expect(fixture.events.withLock { $0.connected.count == 2 })
    for id in fixture.events.withLock({ $0.connected }) { fixture.server.markAuthenticated(id) }

    for count in 3...8 {
      clients.append(try fixture.connect())
      try Self.eventually { fixture.events.withLock { $0.connected.count == count } }
      let id = try #require(fixture.events.withLock { $0.connected.last })
      fixture.server.markAuthenticated(id)
    }
    let ninth = try fixture.connect()
    defer { close(ninth) }
    try Self.awaitEOF(ninth)
    #expect(fixture.events.withLock { $0.connected.count == 8 })
    close(clients.removeFirst())
    try Self.eventually { fixture.events.withLock { $0.closed.count == 1 } }
    clients.append(try fixture.connect())
    try Self.eventually { fixture.events.withLock { $0.connected.count == 9 } }
  }

  @Test func oversizeFrameClosesBeforeNewline() throws {
    let fixture = Fixture()
    defer { fixture.cleanUp() }
    try fixture.server.start()
    let fd = try fixture.connect()
    defer { close(fd) }
    try Self.write(Data(repeating: 65, count: 65_537), to: fd)
    try Self.awaitEOF(fd)
    #expect(fixture.events.withLock { $0.lines.isEmpty && $0.closed.count == 1 })
  }

  @Test func absoluteHandshakeAndFrameDeadlines() throws {
    let fixture = Fixture()
    defer { fixture.cleanUp() }
    try fixture.server.start()
    let timely = try fixture.connect()
    defer { close(timely) }
    try Self.eventually { fixture.events.withLock { $0.connected.count == 1 } }
    let id = try #require(fixture.events.withLock { $0.connected.first })
    try Self.write(Data("init".utf8), to: timely)
    try Self.eventually { fixture.server.bufferedIncomingBytes(for: id) == 4 }
    fixture.clock.advance(4_999_999_999)
    try Self.write(Data("\n".utf8), to: timely)
    try Self.eventually { fixture.events.withLock { $0.lines.count == 1 } }
    fixture.server.markAuthenticated(id)

    let slow = try fixture.connect()
    defer { close(slow) }
    try Self.eventually { fixture.events.withLock { $0.connected.count == 2 } }
    let slowID = try #require(fixture.events.withLock { $0.connected.last })
    for count in 1...4 {
      try Self.write(Data("x".utf8), to: slow)
      try Self.eventually { fixture.server.bufferedIncomingBytes(for: slowID) == count }
      fixture.clock.advance(1_000_000_000)
    }
    fixture.clock.advance(1_000_000_000)
    fixture.server.sweepDeadlines()
    try Self.awaitEOF(slow)
    // Synchronize receipt at a known clock value before measuring assembly.
    let frame = try fixture.connect()
    defer { close(frame) }
    try Self.eventually { fixture.events.withLock { $0.connected.count == 3 } }
    let frameID = try #require(fixture.events.withLock { $0.connected.last })
    fixture.server.markAuthenticated(frameID)
    try Self.write(Data("partial".utf8), to: frame)
    try Self.eventually { fixture.server.bufferedIncomingBytes(for: frameID) == 7 }
    fixture.clock.advance(4_000_000_000)
    try Self.write(Data("x".utf8), to: frame)
    try Self.eventually { fixture.server.bufferedIncomingBytes(for: frameID) == 8 }
    fixture.clock.advance(1_000_000_000)
    fixture.server.sweepDeadlines()
    try Self.awaitEOF(frame)
  }

  @Test func slowReaderHitsQueueAndWriteBounds() throws {
    for overflow in [true, false] {
      let fixture = Fixture()
      defer { fixture.cleanUp() }
      try fixture.server.start()
      let fd = try fixture.connect()
      defer { close(fd) }
      try Self.eventually { fixture.events.withLock { $0.connected.count == 1 } }
      let id = try #require(fixture.events.withLock { $0.connected.first })
      fixture.server.markAuthenticated(id)
      let reply = Data(repeating: 65, count: 1_000_000)
      #expect(fixture.server.send(reply, to: id))
      if overflow {
        #expect(!fixture.server.send(reply, to: id))
      } else {
        fixture.clock.advance(5_000_000_000)
        fixture.server.sweepDeadlines()
      }
      try Self.eventually { fixture.events.withLock { $0.closed == [id] } }
      #expect(!fixture.server.send(reply, to: id))
      let next = try fixture.connect()
      defer { close(next) }
      try Self.eventually { fixture.events.withLock { $0.connected.count == 2 } }
    }
  }

  @Test func outboundFrameCountIsBounded() throws {
    let fixture = Fixture()
    defer { fixture.cleanUp() }
    let sent = OSAllocatedUnfairLock(initialState: [Bool]())
    let fixtureServer = OSAllocatedUnfairLock<MCPSocketServer?>(initialState: nil)
    let server = MCPSocketServer(socketPath: fixture.path, authenticator: Peer(path: "/test/peer"), onConnect: { id, _ in
      let server = fixtureServer.withLock { $0 }
      guard let server else { return }
      server.markAuthenticated(id)
      let accepted = (0..<17).map { _ in server.send(Data("{}".utf8), to: id) }
      sent.withLock { $0 = accepted }
    })
    fixtureServer.withLock { $0 = server }
    defer {
      server.stop()
      fixtureServer.withLock { $0 = nil }
    }
    try server.start()
    let fd = try fixture.connect()
    defer { close(fd) }
    try Self.awaitEOF(fd)
    try Self.eventually { sent.withLock { $0.count == 17 } }
    #expect(sent.withLock { $0 == Array(repeating: true, count: 16) + [false] })
  }

  private struct Peer: MCPPeerAuthenticator {
    var path: String?
    func authenticate(socketFD: Int32) -> MCPAuthenticatedPeer? {
      path.map { .init(executablePath: $0) }
    }
  }

  private final class Clock: MCPMonotonicClock {
    private let now = OSAllocatedUnfairLock(initialState: UInt64(0))
    func nowNanoseconds() -> UInt64 { now.withLock { $0 } }
    func advance(_ nanoseconds: UInt64) { now.withLock { $0 += nanoseconds } }
  }

  private struct Events {
    var connected: [UUID] = []
    var paths: [String] = []
    var peers: [MCPAuthenticatedPeer] = []
    var lines: [Data] = []
    var closed: [UUID] = []
  }

  private final class Fixture {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent("mcp-" + UUID().uuidString.prefix(12))
    var path: String { directory.appendingPathComponent("mcp.sock").path }
    let clock = Clock()
    let events = OSAllocatedUnfairLock(initialState: Events())
    private let authenticator: any MCPPeerAuthenticator
    lazy var server = MCPSocketServer(
      socketPath: path, clock: clock, authenticator: authenticator,
      onConnect: { [events] id, peer in
        events.withLock {
          $0.connected.append(id)
          $0.paths.append(peer.executablePath)
          $0.peers.append(peer)
        }
      },
      onLine: { [events] _, line in events.withLock { $0.lines.append(line) } },
      onClose: { [events] id in events.withLock { $0.closed.append(id) } }
    )

    init(authenticator: any MCPPeerAuthenticator = Peer(path: "/test/peer")) {
      self.authenticator = authenticator
    }

    func cleanUp() {
      server.stop()
      try? FileManager.default.removeItem(at: directory)
    }

    func connect() throws -> Int32 {
      let fd = socket(AF_UNIX, SOCK_STREAM, 0)
      guard fd >= 0 else { throw TestError.io }
      var receiveBuffer: Int32 = 4096
      _ = setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &receiveBuffer, socklen_t(MemoryLayout<Int32>.size))
      var noSignal: Int32 = 1
      _ = setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout<Int32>.size))
      var address = sockaddr_un()
      address.sun_family = sa_family_t(AF_UNIX)
      let length = socklen_t(MemoryLayout<sockaddr_un>.size)
      address.sun_len = UInt8(length)
      withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: path.utf8CString.map { UInt8(bitPattern: $0) }) }
      let status = withUnsafePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(fd, $0, length) }
      }
      guard status == 0 else {
        close(fd)
        throw TestError.io
      }
      return fd
    }
  }

  private enum TestError: Error { case io, timeout }

  private static func eventually(_ predicate: () -> Bool) throws {
    let deadline = DispatchTime.now().uptimeNanoseconds + 2_000_000_000
    while !predicate() {
      guard DispatchTime.now().uptimeNanoseconds < deadline else { throw TestError.timeout }
      usleep(1_000)
    }
  }

  private static func awaitEOF(_ fd: Int32) throws {
    try eventually {
      var byte: UInt8 = 0
      let count = recv(fd, &byte, 1, MSG_DONTWAIT)
      return count == 0 || (count < 0 && errno == ECONNRESET)
    }
  }

  private static func write(_ data: Data, to fd: Int32) throws {
    try data.withUnsafeBytes { bytes in
      var offset = 0
      while offset < bytes.count {
        let count = Darwin.write(fd, bytes.baseAddress?.advanced(by: offset), bytes.count - offset)
        guard count > 0 else { throw TestError.io }
        offset += count
      }
    }
  }
}
