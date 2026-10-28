import CryptoKit
import Darwin
import Foundation
import SwiftSFTP
import XCTest

final class NativeTransportProbeTests: XCTestCase {
    private var fixture: Fixture {
        get throws {
            try Fixture.fromEnvironment()
        }
    }

    func testStrictHostKeySucceedsWithPinnedKeyAndRejectsUnknownAndMismatchBeforeAuth() async throws {
        let fixture = try fixture
        let fingerprint = try Self.sha256Fingerprint(from: fixture.knownHostKey)
        XCTAssertEqual(fingerprint, try fixture.expectedFingerprint)

        let startOffset = try fixture.serverLogOffset
        do {
            let unknown = try fixture.makeClient(key: fixture.plainKey, knownHostsFile: fixture.root.appendingPathComponent("empty_known_hosts"))
            try await unknown.login(timeOut: 10)
            XCTFail("Unknown host key must fail before user authentication")
        } catch is HostKeyVerificationError {
        }
        try await fixture.assertNoAuthenticationSince(startOffset)

        let mismatchOffset = try fixture.serverLogOffset
        do {
            let mismatch = try fixture.makeClient(key: fixture.plainKey, knownHostsFile: fixture.root.appendingPathComponent("wrong_known_hosts"))
            try await mismatch.login(timeOut: 10)
            XCTFail("Mismatched host key must fail before user authentication")
        } catch is HostKeyVerificationError {
        }
        try await fixture.assertNoAuthenticationSince(mismatchOffset)

        let trusted = try fixture.makeClient(key: fixture.plainKey, knownHostsFile: fixture.root.appendingPathComponent("known_hosts"))
        try await trusted.login(timeOut: 10)
        try await trusted.close()
    }

    func testEncryptedKeyPassphraseSFTPListUploadDownloadAndCancellation() async throws {
        let fixture = try fixture
        let client = try fixture.makeClient(
            key: fixture.encryptedKey,
            passphrase: fixture.keyPassphrase,
            knownHostsFile: fixture.root.appendingPathComponent("known_hosts")
        )
        try await client.login(timeOut: 10)
        defer { Task { try? await client.close() } }

        let entries = try await client.listDirectory(path: fixture.remoteDirectory.path)
        XCTAssertTrue(entries.contains { $0.fileName == fixture.listedName })

        let upload = fixture.localDirectory.appendingPathComponent("probe upload.txt")
        let download = fixture.localDirectory.appendingPathComponent("probe download.txt")
        try Data("native sftp probe".utf8).write(to: upload)
        try await client.upload(from: upload, to: fixture.remoteDirectory.appendingPathComponent("probe upload.txt").path) { _, _, _, _ in true }
        try await client.download(from: fixture.remoteDirectory.appendingPathComponent("probe upload.txt").path, to: download) { _, _, _, _ in true }
        XCTAssertEqual(try Data(contentsOf: download), try Data(contentsOf: upload))

        let large = fixture.localDirectory.appendingPathComponent("cancel.bin")
        try Data(repeating: 0x5a, count: 32 * 1024 * 1024).write(to: large)
        let partial = fixture.remoteDirectory.appendingPathComponent("cancel.bin.part").path
        var sawProgress = false
        do {
            try await client.upload(from: large, to: partial) { doneBytes, _, _, _ in
                if doneBytes == 0 || !sawProgress {
                    if doneBytes > 0 { sawProgress = true }
                    return true
                }
                sawProgress = true
                return false
            }
        } catch {
            // Some cancellation paths surface as a transfer error after the remote handle closes.
        }
        XCTAssertTrue(sawProgress, "Upload should consult its cancellation callback after progress")
        let partialSize = (try FileManager.default.attributesOfItem(atPath: partial)[.size] as? NSNumber)?.intValue ?? 0
        XCTAssertGreaterThan(partialSize, 0)
        XCTAssertLessThan(partialSize, 32 * 1024 * 1024)
        XCTAssertFalse(FileManager.default.fileExists(atPath: fixture.remoteDirectory.appendingPathComponent("cancel.bin").path))
    }

    func testSystemOpenSSHAgentStrictTrustAndRemotePTY() async throws {
        let fixture = try fixture
        let knownHosts = fixture.root.appendingPathComponent("known_hosts")
        let command = "test -t 0 && stty size && printf '\\nOPENSSH_PTY_OK\\n'"
        let trusted = try fixture.runSSH(knownHosts: knownHosts, remoteCommand: command)
        XCTAssertEqual(trusted.status, 0, trusted.stderr)
        XCTAssertTrue(trusted.stdout.contains("OPENSSH_PTY_OK"))

        let emptyKnownHosts = fixture.root.appendingPathComponent("empty_known_hosts")
        try Data().write(to: emptyKnownHosts)
        let unknownOffset = try fixture.serverLogOffset
        let unknown = try fixture.runSSH(knownHosts: emptyKnownHosts, remoteCommand: "true")
        XCTAssertEqual(unknown.status, 255)
        try await fixture.assertNoAuthenticationSince(unknownOffset)

        let wrongKnownHosts = fixture.root.appendingPathComponent("wrong_known_hosts")
        let mismatchOffset = try fixture.serverLogOffset
        let mismatch = try fixture.runSSH(knownHosts: wrongKnownHosts, remoteCommand: "true")
        XCTAssertEqual(mismatch.status, 255)
        try await fixture.assertNoAuthenticationSince(mismatchOffset)
    }

    func testSystemOpenSSHInteractiveLocalPTYBridgeAndResizeWithStrictTrust() async throws {
        let fixture = try fixture
        let emptyKnownHosts = fixture.root.appendingPathComponent("empty_known_hosts")
        let wrongKnownHosts = fixture.root.appendingPathComponent("wrong_known_hosts")

        for rejectedKnownHosts in [emptyKnownHosts, wrongKnownHosts] {
            let offset = try fixture.serverLogOffset
            let rejected = try fixture.startPTYSSH(
                knownHostsFile: rejectedKnownHosts,
                remoteCommand: "true",
                rows: 24,
                columns: 80
            )
            try rejected.waitUntilExit(timeout: 5)
            XCTAssertEqual(rejected.process.terminationStatus, 255)
            rejected.close()
            try await fixture.assertNoAuthenticationSince(offset)
        }

        let remoteProgram = #"""
            import fcntl, signal, struct, sys, termios

            def dimensions():
                rows, columns, _, _ = struct.unpack("HHHH", fcntl.ioctl(0, termios.TIOCGWINSZ, b"\0" * 8))
                return f"{rows}x{columns}"

            def resized(_signum, _frame):
                print("PTY_RESIZE:" + dimensions(), flush=True)

            signal.signal(signal.SIGWINCH, resized)
            print("PTY_READY", flush=True)
            print("PTY_SIZE:" + dimensions(), flush=True)
            for _ in range(2):
                line = sys.stdin.readline()
                if not line:
                    sys.exit(2)
                print("PTY_INPUT:" + line.rstrip("\r\n"), flush=True)
            """#
        let program = fixture.localDirectory.appendingPathComponent("pty_bridge_probe.py")
        try remoteProgram.write(to: program, atomically: true, encoding: .utf8)
        let shellQuotedPath = "'" + program.path.replacingOccurrences(of: "'", with: "'\\''") + "'"
        let bridge = try fixture.startPTYSSH(
            knownHostsFile: fixture.root.appendingPathComponent("known_hosts"),
            remoteCommand: "/usr/bin/python3 \(shellQuotedPath)",
            rows: 24,
            columns: 80
        )
        defer { bridge.close() }

        _ = try bridge.read(until: "PTY_READY", timeout: 5)
        _ = try bridge.read(until: "PTY_SIZE:24x80", timeout: 5)
        try bridge.write("before-resize\n")
        _ = try bridge.read(until: "PTY_INPUT:before-resize", timeout: 5)

        try bridge.resize(rows: 40, columns: 132)
        _ = try bridge.read(until: "PTY_RESIZE:40x132", timeout: 5)
        try bridge.write("after-resize\n")
        _ = try bridge.read(until: "PTY_INPUT:after-resize", timeout: 5)
        try bridge.waitUntilExit(timeout: 5)
        XCTAssertEqual(bridge.process.terminationStatus, 0)
    }

    func testSystemOpenSSHSFTPBatchTransferAndCancellationLeavesOnlyStagedPartial() throws {
        let fixture = try fixture
        let local = fixture.root.appendingPathComponent("process upload file.txt")
        let downloaded = fixture.root.appendingPathComponent("process download file.txt")
        let content = Data("OpenSSH batch SFTP probe".utf8)
        try content.write(to: local)
        let remote = fixture.remoteDirectory.appendingPathComponent("process upload file.txt")
        let batch = "put \"\(local.path)\" \"\(remote.path)\"\nls \"\(fixture.remoteDirectory.path)\"\nget \"\(remote.path)\" \"\(downloaded.path)\"\nbye\n"
        let output = try fixture.runSFTP(batch: batch)
        XCTAssertEqual(output.status, 0, output.stderr)
        XCTAssertEqual(try Data(contentsOf: downloaded), content)

        let large = fixture.root.appendingPathComponent("slow process upload.bin")
        try Data(repeating: 0x41, count: 16 * 1024 * 1024).write(to: large)
        let staged = fixture.remoteDirectory.appendingPathComponent("cancel.process.part")
        let process = try fixture.startSFTP(batch: "put \"\(large.path)\" \"\(staged.path)\"\n", limitKbps: 64)
        defer { if process.process.isRunning { process.process.terminate() } }
        let deadline = Date().addingTimeInterval(5)
        while !FileManager.default.fileExists(atPath: staged.path) && process.process.isRunning && Date() < deadline {
            Thread.sleep(forTimeInterval: 0.02)
        }
        XCTAssertTrue(FileManager.default.fileExists(atPath: staged.path), "SFTP should create the caller-selected staging path before cancellation")
        process.process.terminate()
        process.process.waitUntilExit()
        let partialSize = (try FileManager.default.attributesOfItem(atPath: staged.path)[.size] as? NSNumber)?.intValue ?? 0
        XCTAssertLessThan(partialSize, 16 * 1024 * 1024)
        XCTAssertFalse(FileManager.default.fileExists(atPath: fixture.remoteDirectory.appendingPathComponent("cancel.process.final").path))
    }

    private static func sha256Fingerprint(from key: String) throws -> String {
        let fields = key.split(whereSeparator: \.isWhitespace)
        guard fields.count >= 2, let blob = Data(base64Encoded: String(fields[1])) else {
            throw ProbeError.invalidHostKey
        }
        let digest = SHA256.hash(data: blob)
        return "SHA256:" + Data(digest).base64EncodedString().trimmingCharacters(in: CharacterSet(charactersIn: "="))
    }
}

private struct Fixture {
    let host: String
    let port: Int
    let username: String
    let plainKey: URL
    let encryptedKey: URL
    let keyPassphrase: String
    let knownHostKey: String
    let serverLog: URL
    let localDirectory: URL
    let remoteDirectory: URL
    let listedName: String

    var expectedFingerprint: String {
        get throws {
            try String(contentsOf: root.appendingPathComponent("expected_fingerprint"), encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        }
    }

    var root: URL { localDirectory }

    static func fromEnvironment() throws -> Fixture {
        let env = ProcessInfo.processInfo.environment
        guard let host = env["MRW_NATIVE_SSH_HOST"],
              let port = env["MRW_NATIVE_SSH_PORT"].flatMap(Int.init),
              let username = env["MRW_NATIVE_SSH_USER"],
              let root = env["MRW_NATIVE_FIXTURE_ROOT"] else {
            throw XCTSkip("Run Scripts/run-local.sh to provision a disposable loopback OpenSSH server")
        }
        let dir = URL(fileURLWithPath: root, isDirectory: true)
        return Fixture(
            host: host,
            port: port,
            username: username,
            plainKey: dir.appendingPathComponent("plain_key"),
            encryptedKey: dir.appendingPathComponent("encrypted_key"),
            keyPassphrase: try String(contentsOf: dir.appendingPathComponent("key_passphrase"), encoding: .utf8).trimmingCharacters(in: .newlines),
            knownHostKey: try String(contentsOf: dir.appendingPathComponent("known_host_key"), encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines),
            serverLog: dir.appendingPathComponent("sshd.log"),
            localDirectory: dir,
            remoteDirectory: dir.appendingPathComponent("remote", isDirectory: true),
            listedName: "listed file-ß.txt"
        )
    }

    func makeClient(key: URL, passphrase: String? = nil, knownHostsFile: URL) throws -> SFTPClient {
        try SFTPClient(
            openSocketIn: TCPLocation(hostname: host, port: port),
            operationsTimeOut: 10,
            hostKeyAcceptance: .loadFromFile(file: knownHostsFile),
            authentication: UserAuthentication(
                name: username,
                auth: .privateKeys(.init(key, passphrase: passphrase))
            )
        )
    }

    var serverLogOffset: UInt64 {
        get throws {
            let attrs = try FileManager.default.attributesOfItem(atPath: serverLog.path)
            return (attrs[.size] as? NSNumber)?.uint64Value ?? 0
        }
    }

    func assertNoAuthenticationSince(_ offset: UInt64) async throws {
        for _ in 0..<50 {
            let data = try Data(contentsOf: serverLog)
            let start = min(Int(offset), data.count)
            let suffix = String(decoding: data.dropFirst(start), as: UTF8.self)
            XCTAssertFalse(suffix.contains("userauth-request"), "The server saw an authentication request before host trust")
            XCTAssertFalse(suffix.contains("Accepted publickey"), "The server accepted a key before host trust")
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    func runSSH(knownHosts: URL, remoteCommand: String) throws -> ProcessOutput {
        try run(
            executable: "/usr/bin/ssh",
            arguments: ["-tt", "-F", "/dev/null", "-p", String(port)] + strictOptions(knownHosts: knownHosts) + ["\(username)@\(host)", remoteCommand]
        )
    }

    func startPTYSSH(knownHostsFile: URL, remoteCommand: String, rows: UInt16, columns: UInt16) throws -> LocalPTYBridge {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/ssh")
        process.arguments = ["-tt", "-F", "/dev/null", "-p", String(port)] + strictOptions(knownHosts: knownHostsFile) + ["\(username)@\(host)", remoteCommand]
        process.environment = [
            "PATH": "/usr/bin:/bin",
            "HOME": NSHomeDirectory(),
            "LC_ALL": "C",
            "SSH_AUTH_SOCK": ProcessInfo.processInfo.environment["MRW_NATIVE_AGENT_SOCK"] ?? "",
            "TERM": "xterm-256color",
        ]
        return try LocalPTYBridge(process: process, rows: rows, columns: columns)
    }

    func runSFTP(batch: String) throws -> ProcessOutput {
        let running = try startSFTP(batch: batch)
        running.process.waitUntilExit()
        return try running.output()
    }

    func startSFTP(batch: String, limitKbps: Int? = nil) throws -> RunningProcess {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/sftp")
        process.arguments = ["-F", "/dev/null", "-P", String(port)] + (limitKbps.map { ["-l", String($0)] } ?? []) + strictOptions(knownHosts: localDirectory.appendingPathComponent("known_hosts")) + ["-b", "-", "\(username)@\(host)"]
        process.environment = [
            "PATH": "/usr/bin:/bin",
            "HOME": NSHomeDirectory(),
            "LC_ALL": "C",
            "SSH_AUTH_SOCK": ProcessInfo.processInfo.environment["MRW_NATIVE_AGENT_SOCK"] ?? "",
            "TERM": "xterm-256color",
        ]
        let input = Pipe()
        let output = Pipe()
        let error = Pipe()
        process.standardInput = input
        process.standardOutput = output
        process.standardError = error
        try process.run()
        input.fileHandleForWriting.write(Data(batch.utf8))
        try input.fileHandleForWriting.close()
        return RunningProcess(process: process, outputPipe: output, errorPipe: error)
    }

    private func run(executable: String, arguments: [String]) throws -> ProcessOutput {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: executable)
        process.arguments = arguments
        process.environment = [
            "PATH": "/usr/bin:/bin",
            "HOME": NSHomeDirectory(),
            "LC_ALL": "C",
            "SSH_AUTH_SOCK": ProcessInfo.processInfo.environment["MRW_NATIVE_AGENT_SOCK"] ?? "",
            "TERM": "xterm-256color",
        ]
        let input = Pipe()
        let output = Pipe()
        let error = Pipe()
        process.standardInput = input
        process.standardOutput = output
        process.standardError = error
        try process.run()
        try input.fileHandleForWriting.close()
        process.waitUntilExit()
        return ProcessOutput(
            status: Int(process.terminationStatus),
            stdout: String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self),
            stderr: String(decoding: error.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        )
    }

    private func strictOptions(knownHosts: URL) -> [String] {
        [
            "-o", "BatchMode=yes",
            "-o", "StrictHostKeyChecking=yes",
            "-o", "UserKnownHostsFile=\(knownHosts.path)",
            "-o", "GlobalKnownHostsFile=/dev/null",
            "-o", "UpdateHostKeys=no",
            "-o", "CheckHostIP=no",
            "-o", "PasswordAuthentication=no",
            "-o", "KbdInteractiveAuthentication=no",
            "-o", "PreferredAuthentications=publickey",
            "-o", "IdentityFile=none",
            "-o", "IdentitiesOnly=no",
            "-o", "IdentityAgent=\(ProcessInfo.processInfo.environment["MRW_NATIVE_AGENT_SOCK"] ?? "none")",
        ]
    }
}

private final class LocalPTYBridge {
    let process: Process
    private let masterFD: Int32
    private var received = Data()
    private var closed = false

    init(process: Process, rows: UInt16, columns: UInt16) throws {
        self.process = process
        var masterFD: Int32 = -1
        var slaveFD: Int32 = -1
        var size = winsize(ws_row: rows, ws_col: columns, ws_xpixel: 0, ws_ypixel: 0)
        guard openpty(&masterFD, &slaveFD, nil, nil, &size) == 0 else {
            throw ProbeError.systemCall("openpty", errno)
        }
        let flags = fcntl(masterFD, F_GETFL)
        guard flags >= 0, fcntl(masterFD, F_SETFL, flags | O_NONBLOCK) == 0 else {
            let code = errno
            Darwin.close(masterFD)
            Darwin.close(slaveFD)
            throw ProbeError.systemCall("fcntl", code)
        }
        let slave = FileHandle(fileDescriptor: slaveFD, closeOnDealloc: false)
        process.standardInput = slave
        process.standardOutput = slave
        process.standardError = slave
        do {
            try process.run()
        } catch {
            Darwin.close(masterFD)
            Darwin.close(slaveFD)
            throw error
        }
        Darwin.close(slaveFD)
        self.masterFD = masterFD
    }

    deinit {
        close()
    }

    func read(until marker: String, timeout: TimeInterval) throws -> String {
        let expected = Data(marker.utf8)
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if let range = received.range(of: expected) {
                let end = range.upperBound
                let result = Data(received[..<end])
                received.removeSubrange(..<end)
                return String(decoding: result, as: UTF8.self)
            }

            var descriptor = pollfd(fd: masterFD, events: Int16(POLLIN | POLLHUP), revents: 0)
            let remainingMilliseconds = Int32(max(1, min((deadline.timeIntervalSinceNow * 1000).rounded(.up), 1000)))
            let pollResult = poll(&descriptor, 1, remainingMilliseconds)
            if pollResult < 0 {
                if errno == EINTR { continue }
                throw ProbeError.systemCall("poll", errno)
            }
            guard pollResult > 0 else { continue }

            var chunk = [UInt8](repeating: 0, count: 4096)
            let count = chunk.withUnsafeMutableBytes { Darwin.read(masterFD, $0.baseAddress, $0.count) }
            if count > 0 {
                received.append(contentsOf: chunk.prefix(count))
            } else if count == 0 || errno == EIO {
                throw ProbeError.ptyClosed
            } else if errno != EINTR && errno != EAGAIN && errno != EWOULDBLOCK {
                throw ProbeError.systemCall("read", errno)
            }
        }
        throw ProbeError.ptyTimedOut(marker)
    }

    func write(_ text: String) throws {
        let data = Data(text.utf8)
        try data.withUnsafeBytes { bytes in
            guard let base = bytes.baseAddress else { return }
            var offset = 0
            while offset < bytes.count {
                let count = Darwin.write(masterFD, base.advanced(by: offset), bytes.count - offset)
                if count > 0 {
                    offset += count
                } else if errno != EINTR {
                    throw ProbeError.systemCall("write", errno)
                }
            }
        }
    }

    func resize(rows: UInt16, columns: UInt16) throws {
        var size = winsize(ws_row: rows, ws_col: columns, ws_xpixel: 0, ws_ypixel: 0)
        guard ioctl(masterFD, TIOCSWINSZ, &size) == 0 else {
            throw ProbeError.systemCall("ioctl(TIOCSWINSZ)", errno)
        }
        guard kill(process.processIdentifier, SIGWINCH) == 0 else {
            throw ProbeError.systemCall("kill(SIGWINCH)", errno)
        }
    }

    func waitUntilExit(timeout: TimeInterval) throws {
        let deadline = Date().addingTimeInterval(timeout)
        while process.isRunning && Date() < deadline {
            Thread.sleep(forTimeInterval: 0.01)
        }
        guard !process.isRunning else { throw ProbeError.processTimedOut }
        process.waitUntilExit()
    }

    func close() {
        guard !closed else { return }
        closed = true
        if process.isRunning {
            process.terminate()
            let deadline = Date().addingTimeInterval(1)
            while process.isRunning && Date() < deadline {
                Thread.sleep(forTimeInterval: 0.01)
            }
            if process.isRunning { _ = kill(process.processIdentifier, SIGKILL) }
            process.waitUntilExit()
        }
        Darwin.close(masterFD)
    }
}

private struct ProcessOutput {
    let status: Int
    let stdout: String
    let stderr: String
}

private struct RunningProcess {
    let process: Process
    let outputPipe: Pipe
    let errorPipe: Pipe

    func output() throws -> ProcessOutput {
        ProcessOutput(
            status: Int(process.terminationStatus),
            stdout: String(decoding: outputPipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self),
            stderr: String(decoding: errorPipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        )
    }
}

private enum ProbeError: Error {
    case invalidHostKey
    case processTimedOut
    case ptyClosed
    case ptyTimedOut(String)
    case systemCall(String, Int32)
}
