import Darwin
import Foundation
import XCTest
@testable import AppCore

final class RdpSSHTunnelCoordinatorTests: XCTestCase {
  private let bastion = RdpSSHTunnelBastion(hostID: "ssh", host: "ssh.test", port: 22, username: "alice")

  func testArgumentsIsolateConfigAndRestrictForwardingToLoopback() {
    let args = RdpSSHTunnelCoordinator.buildSSHArguments(
      bastion: bastion, targetHost: "::1", targetPort: 3389, localPort: 54321,
      knownHostsURL: URL(fileURLWithPath: "/tmp/known hosts")
    )
    XCTAssertEqual(Array(args.suffix(2)), ["--", "alice@ssh.test"])
    XCTAssertEqual(Array(args.prefix(4)), ["-F", "/dev/null", "-N", "-T"])
    for option in ["BatchMode=yes", "StrictHostKeyChecking=yes", "GlobalKnownHostsFile=/dev/null",
                   "ExitOnForwardFailure=yes", "ForwardAgent=no", "ForwardX11=no"] {
      XCTAssertTrue(args.contains(option), option)
    }
    XCTAssertEqual(args.firstIndex(of: "-L").map { args[$0 + 1] }, "127.0.0.1:54321:[::1]:3389")
  }

  func testRejectsInvalidBastionDestination() async throws {
    let coordinator = RdpSSHTunnelCoordinator()
    let url = URL(fileURLWithPath: "/tmp/mrw-absent-\(UUID().uuidString)/known_hosts")
    for value in ["", "-option", "a b", "a\nb", "a\u{1F}b", "a@b"] {
      for (user, host) in [(value, "ssh.test"), ("alice", value)] {
        do {
          let tunnel = try await coordinator.startTunnel(
            bastion: .init(hostID: "ssh", host: host, port: 22, username: user),
            targetHost: "win.test", targetPort: 3389, targetHostID: nil, knownHostsURL: url
          )
          tunnel.stop()
          XCTFail("Unexpected tunnel for invalid bastion destination")
        } catch {
          XCTAssertEqual(error as? RdpSSHTunnelError, .invalidEndpoint)
        }
      }
    }
  }

  func testRejectsSelfReferenceAndMissingTrustBeforeAllocatingPort() async throws {
    let coordinator = RdpSSHTunnelCoordinator(portAllocator: {
      XCTFail("Port allocation must follow trust verification")
      throw RdpSSHTunnelError.portAllocationFailed
    })
    let url = URL(fileURLWithPath: "/tmp/mrw-absent-\(UUID().uuidString)/known_hosts")
    for (targetID, expected): (String?, RdpSSHTunnelError) in [
      (bastion.hostID, .selfReferentialBastion), (nil, .bastionHostKeyUntrusted),
    ] {
      do {
        let tunnel = try await coordinator.startTunnel(
          bastion: bastion, targetHost: "win.test", targetPort: 3389, targetHostID: targetID, knownHostsURL: url
        )
        tunnel.stop()
        XCTFail("Unexpected tunnel")
      } catch {
        XCTAssertEqual(error as? RdpSSHTunnelError, expected)
      }
    }
  }

  func testHelperStartRoundTripKeepsLogicalAndTransportEndpointsSeparate() throws {
    let start = RdpHelperMessage.start(
      host: "win-prod.internal", port: 3389, width: 1024, height: 768, scaleFactor: 100,
      transportHost: "127.0.0.1", transportPort: 54321
    )
    let decoded = try RdpHelperMessage.decode(body: Data(start.encoded().dropFirst(4)))
    XCTAssertEqual(decoded, start)
    guard case .start(let host, let port, _, _, _, _, _, _, let transportHost, let transportPort) = decoded else {
      return XCTFail("Expected helper start command")
    }
    let config = RdpSessionConfiguration(
      host: host, port: port, username: "alice", credentialRefID: nil,
      transportHost: transportHost, transportPort: transportPort
    )
    XCTAssertEqual(config.host, "win-prod.internal")
    XCTAssertEqual(config.port, 3389)
    XCTAssertEqual(config.transportHost, "127.0.0.1")
    XCTAssertEqual(config.transportPort, 54321)
    XCTAssertTrue(RdpSessionConfiguration.isValidTransport(host: nil, port: nil))
    XCTAssertFalse(RdpSessionConfiguration.isValidTransport(host: transportHost, port: nil))
    XCTAssertFalse(RdpSessionConfiguration.isValidTransport(host: host, port: transportPort))
  }

  func testFixtureRetriesOccupiedPortForwardsEchoAndStops() async throws {
    let fixture = try fixtureConfiguration()
    let attempts = Attempts()
    // The fixture echo server already owns this port.
    let coordinator = RdpSSHTunnelCoordinator {
      if attempts.increment() == 1 { return fixture.targetPort }
      return try RdpSSHTunnelCoordinator.ephemeralPort()
    }
    let tunnel = try await coordinator.startTunnel(
      bastion: fixture.bastion, targetHost: "127.0.0.1", targetPort: fixture.targetPort, targetHostID: nil,
      knownHostsURL: fixture.root.appendingPathComponent("known_hosts")
    )
    defer { tunnel.stop() }
    XCTAssertEqual(attempts.count, 2)
    XCTAssertEqual(tunnel.localHost, "127.0.0.1")
    let fd = try connectLoopback(tunnel.localPort)
    defer { close(fd) }
    var timeout = timeval(tv_sec: 2, tv_usec: 0)
    XCTAssertEqual(setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size)), 0)
    let payload = Array("rdp tunnel echo\n".utf8)
    XCTAssertEqual(payload.withUnsafeBytes { send(fd, $0.baseAddress, $0.count, 0) }, payload.count)
    var reply = [UInt8](repeating: 0, count: payload.count)
    XCTAssertEqual(reply.withUnsafeMutableBytes { recv(fd, $0.baseAddress, $0.count, MSG_WAITALL) }, payload.count)
    XCTAssertEqual(reply, payload)
    tunnel.stop()
    tunnel.stop()
    XCTAssertThrowsError(try connectLoopback(tunnel.localPort))
  }

  func testFixtureRejectsMismatchBeforeAuthenticating() async throws {
    let fixture = try fixtureConfiguration()
    let log = fixture.root.appendingPathComponent("sshd.log")
    let offset = try Data(contentsOf: log).count
    do {
      let tunnel = try await RdpSSHTunnelCoordinator().startTunnel(
        bastion: fixture.bastion, targetHost: "127.0.0.1", targetPort: fixture.targetPort, targetHostID: nil,
        knownHostsURL: fixture.root.appendingPathComponent("wrong_known_hosts")
      )
      tunnel.stop()
      XCTFail("Unexpected tunnel")
    } catch {
      XCTAssertEqual(error as? RdpSSHTunnelError, .bastionHostKeyMismatch)
    }
    let latest = try Data(contentsOf: log).dropFirst(offset)
    XCTAssertFalse(String(decoding: latest, as: UTF8.self).contains("Accepted publickey"))
  }

  private func fixtureConfiguration() throws -> (root: URL, bastion: RdpSSHTunnelBastion, targetPort: Int) {
    let env = ProcessInfo.processInfo.environment
    guard let host = env["MRW_NATIVE_SSH_HOST"],
          let port = env["MRW_NATIVE_SSH_PORT"].flatMap(Int.init),
          let username = env["MRW_NATIVE_SSH_USER"],
          let targetPort = env["MRW_NATIVE_TUNNEL_TARGET_PORT"].flatMap(Int.init),
          let fixtureRoot = env["MRW_NATIVE_FIXTURE_ROOT"] else {
      throw XCTSkip("Run ./run-ssh-fixture.sh to exercise the disposable bastion.")
    }
    let root = URL(fileURLWithPath: fixtureRoot)
    return (root, RdpSSHTunnelBastion(
      hostID: "ssh", host: host, port: port, username: username, identityFilePath: root.appendingPathComponent("agent_key").path
    ), targetPort)
  }

  private func connectLoopback(_ port: Int) throws -> Int32 {
    let fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP)
    guard fd >= 0 else { throw POSIXError(.EIO) }
    var address = sockaddr_in()
    address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    address.sin_family = sa_family_t(AF_INET)
    address.sin_addr.s_addr = inet_addr("127.0.0.1")
    address.sin_port = in_port_t(port).bigEndian
    let status = withUnsafePointer(to: &address) {
      $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
    }
    guard status == 0 else {
      close(fd)
      throw POSIXError(.ECONNREFUSED)
    }
    return fd
  }

  private final class Attempts: @unchecked Sendable {
    private let lock = NSLock()
    private var value = 0
    var count: Int { lock.withLock { value } }

    func increment() -> Int {
      lock.withLock {
        value += 1
        return value
      }
    }
  }
}
