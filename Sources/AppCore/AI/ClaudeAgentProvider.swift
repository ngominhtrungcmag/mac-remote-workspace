import CoreFoundation
import Darwin
import Foundation
import os

public struct AICLIAgentStatus: Equatable, Sendable {
  public let isInstalled: Bool
  public let isAuthenticated: Bool
  public let resolvedPath: String?
  public let version: String?
  public let detail: String?
}

public protocol ClaudeManagedPolicyChecking: Sendable {
  func hasManagedPolicy() throws -> Bool
}

public struct MacOSClaudeManagedPolicyChecker: ClaudeManagedPolicyChecking {
  private let managedDirectory: URL
  private let preferencesDirectory: URL
  private let configurationDirectory: URL
  private let isForced: @Sendable (String) -> Bool

  public init() {
    self.init(
      managedDirectory: URL(fileURLWithPath: "/Library/Application Support/ClaudeCode"),
      preferencesDirectory: URL(fileURLWithPath: "/Library/Managed Preferences"),
      configurationDirectory: FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".claude"),
      isForced: { CFPreferencesAppValueIsForced($0 as CFString, "com.anthropic.claudecode" as CFString) }
    )
  }

  init(managedDirectory: URL, preferencesDirectory: URL, configurationDirectory: URL,
       isForced: @escaping @Sendable (String) -> Bool) {
    self.managedDirectory = managedDirectory
    self.preferencesDirectory = preferencesDirectory
    self.configurationDirectory = configurationDirectory
    self.isForced = isForced
  }

  public func hasManagedPolicy() throws -> Bool {
    if try entry(at: managedDirectory.appendingPathComponent("managed-settings.json")) != nil { return true }
    let fragments = managedDirectory.appendingPathComponent("managed-settings.d")
    if let metadata = try entry(at: fragments) {
      guard metadata.st_mode & S_IFMT == S_IFDIR else { return true }
      if try !FileManager.default.contentsOfDirectory(atPath: fragments.path).isEmpty { return true }
    }

    for directory in [preferencesDirectory, preferencesDirectory.appendingPathComponent(NSUserName())] {
      if try entry(at: directory.appendingPathComponent("com.anthropic.claudecode.plist")) != nil { return true }
    }
    if ["hooks", "enabledPlugins", "allowManagedHooksOnly", "settings"].contains(where: isForced) { return true }

    let remote = configurationDirectory.appendingPathComponent("remote-settings.json")
    guard try entry(at: remote) != nil else { return false }
    let fd = open(remote.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
    guard fd >= 0 else { return true }
    let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    var metadata = stat()
    guard fstat(fd, &metadata) == 0, metadata.st_mode & S_IFMT == S_IFREG else { return true }
    let limit = 1024 * 1024
    guard let data = try file.read(upToCount: limit + 1), data.count <= limit,
          let dictionary = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return true }
    return !dictionary.isEmpty
  }

  private func entry(at url: URL) throws -> stat? {
    var metadata = stat()
    if lstat(url.path, &metadata) == 0 { return metadata }
    if errno == ENOENT { return nil }
    throw AIProviderError.unavailable
  }
}

public struct ClaudeAgentProvider: AIProviderService {
  private let agent: CLIAgentProvider

  public init(profile: AIProviderProfile, policy: AIEnvironmentPolicy = .init(),
              approvedChatRequest: AICloudApprovedRequest? = nil, confirmedPayload: String? = nil,
              trustCustomExecutable: Bool = false, discovery: AgentCLIDiscovery = .init(),
              managedPolicyChecker: any ClaudeManagedPolicyChecking = MacOSClaudeManagedPolicyChecker()) throws {
    agent = try .init(kind: .claudeAgent, profile: profile, policy: policy, approval: approvedChatRequest,
      confirmedPayload: confirmedPayload, trustCustomExecutable: trustCustomExecutable, discovery: discovery,
      managedPolicyChecker: managedPolicyChecker)
  }

  public func status() async throws -> AICLIAgentStatus { try await agent.status() }
  public func testConnection() async throws -> AIProviderConnectionCheckResult { try await agent.testConnection() }
  public func generateDraft(prompt: String) async throws -> String { try await agent.generateDraft(prompt: prompt) }
  public func streamDraft(prompt: String) -> AsyncThrowingStream<String, Error> { agent.streamDraft(prompt: prompt) }
  public func streamChat(request: AIChatRequest) -> AsyncThrowingStream<AIChatStreamEvent, Error> { agent.streamChat(request: request) }

  static let arguments = ["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages",
    "--no-session-persistence", "--disable-slash-commands", "--setting-sources", "", "--tools", "", "--strict-mcp-config",
    "--settings", #"{"disableAllHooks":true}"#]

  static func consume(_ event: [String: Any], sawDelta: inout Bool, completed: inout Bool) throws -> String {
    switch event["type"] as? String {
    case "stream_event":
      let inner = event["event"] as? [String: Any]
      if inner?["type"] as? String == "content_block_start",
         let block = inner?["content_block"] as? [String: Any], block["type"] as? String == "tool_use" {
        throw AIProviderError.invalidResponse
      }
      if inner?["type"] as? String == "content_block_delta", let delta = inner?["delta"] as? [String: Any],
         delta["type"] as? String == "text_delta", let text = delta["text"] as? String {
        if !text.isEmpty { sawDelta = true }
        return text
      }
    case "result":
      guard event["is_error"] as? Bool == false else { throw AIProviderError.requestFailed }
      completed = true
      if !sawDelta { return event["result"] as? String ?? "" }
    case "error":
      throw AIProviderError.requestFailed
    default: break
    }
    return ""
  }
}

struct CLIAgentProvider: AIProviderService {
  let profile: AIProviderProfile
  let policy: AIEnvironmentPolicy
  let approval: AICloudApprovedRequest?
  let confirmedPayload: String?
  let trustCustomExecutable: Bool
  let discovery: AgentCLIDiscovery
  let verifiedContainmentVersions: Set<String>
  let managedPolicyChecker: any ClaudeManagedPolicyChecking

  init(kind: AIProviderKind, profile: AIProviderProfile, policy: AIEnvironmentPolicy, approval: AICloudApprovedRequest?,
       confirmedPayload: String?, trustCustomExecutable: Bool, discovery: AgentCLIDiscovery,
       verifiedContainmentVersions: Set<String> = [],
       managedPolicyChecker: any ClaudeManagedPolicyChecking = MacOSClaudeManagedPolicyChecker()) throws {
    try profile.validateCLI()
    guard profile.kind == kind, profile.isEnabled else { throw AIProviderError.invalidProfile }
    self.profile = profile
    self.policy = policy
    self.approval = approval
    self.confirmedPayload = confirmedPayload
    self.trustCustomExecutable = trustCustomExecutable
    self.discovery = discovery
    self.verifiedContainmentVersions = verifiedContainmentVersions
    self.managedPolicyChecker = managedPolicyChecker
  }

  private func checkManagedPolicy() throws {
    guard profile.kind != .claudeAgent || (try? managedPolicyChecker.hasManagedPolicy()) == false else {
      throw AIProviderError.unavailable
    }
  }

  func status() async throws -> AICLIAgentStatus {
    do {
      try checkManagedPolicy()
    } catch {
      return .init(isInstalled: (try? discovery.resolve(profile: profile,
        trustCustomExecutable: trustCustomExecutable)) != nil, isAuthenticated: false, resolvedPath: nil,
        version: nil, detail: "Claude Code is blocked because its managed policy is active or could not be verified.")
    }
    let kind = profile.kind
    return try await AgentCLIProcess.withStagedExecutable(profile: profile, discovery: discovery,
      trustCustomExecutable: trustCustomExecutable) { runner, original in
        let version: String
        if kind == .codexCLI {
          do {
            version = try await CodexAgentProvider.probe(runner, verifiedContainmentVersions: verifiedContainmentVersions)
          } catch CodexAgentProvider.ContainmentError.unverifiedRelease(let version) {
            let error = CodexAgentProvider.ContainmentError.unverifiedRelease(version)
            return AICLIAgentStatus(isInstalled: true, isAuthenticated: false, resolvedPath: original.path,
              version: version, detail: error.localizedDescription)
          }
        } else {
          version = String(decoding: try await runner.run(["--version"]), as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let authenticated: Bool
        do {
          let auth = try await runner.run(kind == .codexCLI ? ["login", "status"] : ["auth", "status"])
          if kind == .claudeAgent {
            let json = try JSONSerialization.jsonObject(with: auth) as? [String: Any]
            authenticated = json?["loggedIn"] as? Bool == true
          } else {
            authenticated = true
          }
        } catch is CancellationError { throw CancellationError() }
        catch { authenticated = false }
        return AICLIAgentStatus(isInstalled: true, isAuthenticated: authenticated, resolvedPath: original.path,
          version: version, detail: authenticated ? nil : "Sign in to the CLI in Terminal.")
      }
  }

  func testConnection() async throws -> AIProviderConnectionCheckResult {
    let start = ContinuousClock.now
    try checkManagedPolicy()
    let status = try await status()
    if profile.kind == .codexCLI, let version = status.version, !verifiedContainmentVersions.contains(version) {
      throw CodexAgentProvider.ContainmentError.unverifiedRelease(version)
    }
    guard status.isAuthenticated else { throw AIProviderError.requestFailed }
    let elapsed = start.duration(to: .now).components
    return .init(latencyMs: Int(elapsed.seconds * 1000 + elapsed.attoseconds / 1_000_000_000_000_000))
  }

  func generateDraft(prompt: String) async throws -> String {
    var text = ""
    for try await delta in streamDraft(prompt: prompt) { text += delta }
    return text
  }

  func streamDraft(prompt: String) -> AsyncThrowingStream<String, Error> {
    do {
      try policy.validate(providerKind: profile.kind)
      let safe = AIRedactionFilter.cloudPreview(prompt)
      guard !safe.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
            safe.utf8.count <= 65536 else { throw AIProviderError.invalidInput }
      guard safe == confirmedPayload, !policy.isProduction else { throw AIProviderError.cloudApprovalRequired }
      let payload = AIPromptDefense.systemGuardrailInstruction + "\n" + safe
      guard payload.utf8.count <= 65536 else { throw AIProviderError.invalidInput }
      return stream(payload)
    } catch { return .failure(error) }
  }

  func streamChat(request: AIChatRequest) -> AsyncThrowingStream<AIChatStreamEvent, Error> {
    do {
      try policy.validate(providerKind: profile.kind)
      let model = profile.modelName ?? ""
      let digest = try AICloudApprovalHasher.canonicalDigest(request: request, providerKind: profile.kind, modelName: model)
      guard let approval, approval.serializedPayloadSHA256 == digest, approval.imageSHA256s.isEmpty,
            approval.providerKind == profile.kind, approval.modelName == model, approval.sessionID == request.sessionID,
            !policy.isProduction || approval.productionApproved else { throw AIProviderError.cloudApprovalRequired }
      let output = stream(try AICloudApprovalHasher.renderedCLIPrompt(request: request))
      return AsyncThrowingStream { continuation in
        let task = Task {
          do {
            for try await delta in output { continuation.yield(.textDelta(delta)) }
            continuation.yield(.finished(stopReason: nil))
            continuation.finish()
          } catch { continuation.finish(throwing: error) }
        }
        continuation.onTermination = { _ in task.cancel() }
      }
    } catch { return .failure(error) }
  }

  private struct Output {
    var filter = AIPromptDefense.StreamingTagFilter()
    var sawDelta = false
    var hasText = false
    var completed = false
  }

  private func stream(_ prompt: String) -> AsyncThrowingStream<String, Error> {
    AsyncThrowingStream { continuation in
      let task = Task {
        do {
          try checkManagedPolicy()
          try await AgentCLIProcess.withStagedExecutable(profile: profile, discovery: discovery,
            trustCustomExecutable: trustCustomExecutable) { runner, _ in
              let codex = profile.kind == .codexCLI
              var args = ClaudeAgentProvider.arguments
              if codex {
                _ = try await CodexAgentProvider.probe(runner, verifiedContainmentVersions: verifiedContainmentVersions)
                args = CodexAgentProvider.arguments(cwd: runner.workingDirectory)
              }
              if let model = profile.modelName { args += ["--model", model] }
              if codex { args.append("-") }
              let output = OSAllocatedUnfairLock(initialState: Output())
              _ = try await runner.run(args, input: prompt) { line in
                try output.withLock { state in
                  guard let event = try JSONSerialization.jsonObject(with: line) as? [String: Any] else {
                    throw AIProviderError.invalidResponse
                  }
                  let text = try codex
                    ? CodexAgentProvider.consume(event, completed: &state.completed)
                    : ClaudeAgentProvider.consume(event, sawDelta: &state.sawDelta, completed: &state.completed)
                  let safe = state.filter.push(text)
                  if !safe.isEmpty {
                    state.hasText = true
                    continuation.yield(safe)
                  }
                }
              }
              try output.withLock { state in
                let tail = state.filter.finish()
                guard state.completed, state.hasText || !tail.isEmpty else { throw AIProviderError.invalidResponse }
                if !tail.isEmpty { continuation.yield(tail) }
              }
            }
          continuation.finish()
        } catch { continuation.finish(throwing: error) }
      }
      continuation.onTermination = { _ in task.cancel() }
    }
  }
}
