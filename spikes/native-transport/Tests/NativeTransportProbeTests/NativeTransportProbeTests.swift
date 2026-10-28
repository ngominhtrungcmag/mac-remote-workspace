import CryptoKit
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
}
