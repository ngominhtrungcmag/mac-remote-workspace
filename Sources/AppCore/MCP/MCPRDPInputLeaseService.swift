import CryptoKit
import Foundation
import os

public protocol MCPRDPInputTransport: AnyObject, Sendable {
  var transportID: UUID { get }
  var isViewOnly: Bool { get }
  var isControlCleanupLocked: Bool { get }
  func latestFrameSnapshot() -> (frame: RdpFramebuffer, geometryGeneration: UInt64, contentGeneration: UInt64)?
  var localInputGeneration: UInt64 { get }
  func acquireMCPInputFence(expectedLocalInputGeneration: UInt64?) -> UInt64?
  func dispatchMCPInput(
    _ messages: [RdpHelperMessage], fenceGeneration: UInt64,
    expectedGeometryGeneration: UInt64, expectedContentGeneration: UInt64,
    withAuthorizationFence: @escaping @Sendable ((@escaping @Sendable () -> RdpInputDispatchOutcome?) -> RdpInputDispatchOutcome?) -> RdpInputDispatchOutcome?
  ) async -> RdpInputDispatchOutcome
  @discardableResult func preemptMCPInputAndReleaseHeld() -> Bool
}

#if DEBUG
// Test transports that only exercise lease acquisition cannot dispatch input.
extension MCPRDPInputTransport {
  public func dispatchMCPInput(
    _ messages: [RdpHelperMessage], fenceGeneration: UInt64,
    expectedGeometryGeneration: UInt64, expectedContentGeneration: UInt64,
    withAuthorizationFence: @escaping @Sendable ((@escaping @Sendable () -> RdpInputDispatchOutcome?) -> RdpInputDispatchOutcome?) -> RdpInputDispatchOutcome?
  ) async -> RdpInputDispatchOutcome {
    .notDispatched
  }
}
#endif

extension NativeRdpSession: MCPRDPInputTransport {}

public struct MCPRDPLeaseSummary: Identifiable, Equatable, Sendable {
  public var id: UUID { leaseID }
  public let leaseID: UUID
  public let peerID: UUID
  public let sessionID: UUID
  public let epoch: UUID
  public let expiresAt: Date
}

public enum MCPRDPLeaseState: String, Equatable, Sendable {
  case active, expired, released
}

struct MCPRDPInputFailure: Error {
  enum Code: String, Error {
    case consentRequired = "CONSENT_REQUIRED", leaseBusy = "LEASE_BUSY", leaseExpired = "LEASE_EXPIRED"
    case viewOnly = "VIEW_ONLY", staleObservation = "STALE_OBSERVATION", actionIDReused = "ACTION_ID_REUSED"
    case unsupportedKey = "UNSUPPORTED_KEY", unavailable = "UNAVAILABLE", busy = "BUSY"
    case invalidRequest = "INVALID_REQUEST", accessDenied = "ACCESS_DENIED", dispatchFailed = "DISPATCH_FAILED"
    case deadlineExceeded = "DEADLINE_EXCEEDED"
    case outcomeUnknown = "OUTCOME_UNKNOWN", cancelled = "CANCELLED"
    case disabled = "DISABLED", stopped = "STOPPED"

    var message: String {
      switch self {
      case .consentRequired: "A new local control confirmation is required."
      case .leaseBusy: "This session already has a controller."
      case .leaseExpired: "The control lease has ended."
      case .viewOnly: "The session is view-only."
      case .staleObservation: "Capture a fresh screenshot before sending input."
      case .actionIDReused: "The action ID was already used with different arguments."
      case .unsupportedKey: "The key is unsupported."
      case .unavailable: "RDP control is unavailable."
      case .busy: "The action is pending or the action limit was reached."
      case .invalidRequest: "The arguments are invalid."
      case .accessDenied: "Access to RDP control was denied."
      case .dispatchFailed: "Input did not reach the transport write boundary."
      case .deadlineExceeded: "The action timed out before reaching the remote session."
      case .outcomeUnknown: "Input may have reached the remote session."
      case .cancelled: "The action was cancelled."
      case .disabled: "AI Agents are disabled."
      case .stopped: "AI Agents have been stopped."
      }
    }
  }

  let code: Code
  let actionID: UUID?

  var result: MCPToolResult {
    var json: MCPJSONValue = [
      "code": .string(code.rawValue), "message": .string(code.message),
      "effect": code == .outcomeUnknown ? "unknown" : "none",
    ]
    if let actionID { json = json.setting("actionId", to: .string(actionID.uuidString)) }
    return .error(json.compactText)
  }
}

// The agent actor owns this state. No lease or action-table mutation suspends.
struct MCPRDPInputLeaseService {
  typealias Code = MCPRDPInputFailure.Code

  struct Owner: Hashable {
    let peerID: UUID
    let sessionID: UUID
    let epoch: UUID
  }

  struct Lease {
    let summary: MCPRDPLeaseSummary
    let grantID: UUID
    let transportID: UUID
    let fence: UInt64
    let deadline: UInt64
    var transport: (any MCPRDPInputTransport)?
    var state: MCPRDPLeaseState = .active

    var result: MCPToolResult {
      let json: MCPJSONValue = [
        "leaseId": .string(summary.id.uuidString), "state": .string(state.rawValue),
        "expiresAt": .string(summary.expiresAt.ISO8601Format(.init(includingFractionalSeconds: true))),
      ]
      return .text(json.compactText)
    }
  }

  struct Action {
    let digest: Data
    var result: MCPToolResult?
  }

  struct Acquisition {
    let token: UUID
    let owner: Owner
    let grantID: UUID
    let startLocalInputGeneration: UInt64
  }

  struct QueueEntry {
    let id: UUID
    let ready: AsyncStream<Void>.Continuation
  }

  let clock: any MCPMonotonicClock
  private let digestKey = SymmetricKey(size: .bits256)
  private struct SessionEpoch: Hashable {
    let sessionID: UUID
    let epoch: UUID
  }

  private var actionCounts: [SessionEpoch: Int] = [:]
  private var actions: [Owner: [UUID: Action]] = [:]
  private var leases: [UUID: Lease] = [:]
  private var active: [UUID: UUID] = [:]
  private var acquisitions: [UUID: Acquisition] = [:]
  private var queues: [UUID: [QueueEntry]] = [:]

  init(clock: any MCPMonotonicClock) { self.clock = clock }

  var activeSummaries: [MCPRDPLeaseSummary] {
    active.values.compactMap { leases[$0]?.summary }.sorted { $0.id.uuidString < $1.id.uuidString }
  }

  var activeGrantIDs: Set<UUID> { Set(active.values.compactMap { leases[$0]?.grantID }) }
  var owners: Set<Owner> { Set(actions.keys) }
  var nextExpiry: UInt64? { active.values.compactMap { leases[$0]?.deadline }.min() }

  mutating func claim(owner: Owner, actionID: UUID, request: MCPRDPInputRequest) throws -> MCPToolResult? {
    let digest = Data(HMAC<SHA256>.authenticationCode(for: request.canonicalPayload, using: digestKey))
    if let existing = actions[owner]?[actionID] {
      guard existing.digest == digest else { throw Code.actionIDReused }
      guard let result = existing.result else { throw Code.busy }
      return result
    }
    let sessionEpoch = SessionEpoch(sessionID: owner.sessionID, epoch: owner.epoch)
    guard actionCounts[sessionEpoch, default: 0] < 1024 else { throw Code.busy }
    actionCounts[sessionEpoch, default: 0] += 1
    actions[owner, default: [:]][actionID] = Action(digest: digest)
    return nil
  }

  mutating func complete(owner: Owner, actionID: UUID, result: MCPToolResult) {
    actions[owner]?[actionID]?.result = result
  }

  static func check(_ transport: any MCPRDPInputTransport) throws {
    guard !transport.isViewOnly else { throw Code.viewOnly }
    guard !transport.isControlCleanupLocked else { throw Code.unavailable }
  }

  mutating func reserveAcquisition(
    owner: Owner, grantID: UUID, token: UUID, transport: any MCPRDPInputTransport, startLocalInputGeneration: UInt64
  ) throws {
    let sessionID = owner.sessionID
    expireDueLeases()
    try Self.check(transport)
    guard active[sessionID] == nil, acquisitions[sessionID] == nil else { throw Code.leaseBusy }
    acquisitions[sessionID] = Acquisition(
      token: token, owner: owner, grantID: grantID, startLocalInputGeneration: startLocalInputGeneration
    )
  }

  mutating func endAcquisition(sessionID: UUID, token: UUID) {
    if acquisitions[sessionID]?.token == token { acquisitions[sessionID] = nil }
  }

  mutating func acquire(
    grant: MCPSessionGrant, durationMs: Int, token: UUID, transport: any MCPRDPInputTransport
  ) throws -> Lease {
    guard let acquisition = acquisitions[grant.sessionID], acquisition.token == token else { throw Code.cancelled }
    try Self.check(transport)
    let now = clock.nowNanoseconds()
    guard now < grant.expiresAtNanoseconds else { throw Code.accessDenied }
    let duration = min(grant.expiresAtNanoseconds - now, UInt64(durationMs) * 1_000_000)
    guard let fence = transport.acquireMCPInputFence(expectedLocalInputGeneration: acquisition.startLocalInputGeneration) else {
      throw transport.localInputGeneration != acquisition.startLocalInputGeneration ? Code.cancelled : Code.unavailable
    }
    let summary = MCPRDPLeaseSummary(
      leaseID: UUID(), peerID: grant.peerID, sessionID: grant.sessionID, epoch: grant.epoch,
      expiresAt: min(grant.expiresAtDate, Date().addingTimeInterval(Double(duration) / 1_000_000_000))
    )
    let lease = Lease(
      summary: summary, grantID: grant.id, transportID: transport.transportID,
      fence: fence, deadline: now + duration, transport: transport
    )
    leases[summary.id] = lease
    active[summary.sessionID] = summary.id
    return lease
  }

  mutating func ownedLease(_ id: UUID, owner: Owner) throws -> Lease {
    expireDueLeases()
    guard let lease = leases[id], lease.summary.peerID == owner.peerID,
          lease.summary.sessionID == owner.sessionID, lease.summary.epoch == owner.epoch else {
      throw Code.accessDenied
    }
    return lease
  }

  mutating func release(_ id: UUID) {
    finish(id, state: .released)
  }

  mutating func revokeLease(sessionID: UUID, transportID: UUID, matchingFence fence: UInt64) -> MCPRDPLeaseSummary? {
    guard let id = active[sessionID], let lease = leases[id],
          lease.transportID == transportID, lease.fence == fence else { return nil }
    release(id)
    return lease.summary
  }

  mutating func revokeLease(sessionID: UUID, matchingLeaseID leaseID: UUID) -> MCPRDPLeaseSummary? {
    guard active[sessionID] == leaseID, let lease = leases[leaseID] else { return nil }
    release(leaseID)
    return lease.summary
  }

  private mutating func finish(_ id: UUID, state: MCPRDPLeaseState) {
    guard let lease = leases[id], lease.state == .active else { return }
    leases[id]?.state = state
    active[lease.summary.sessionID] = nil
    leases[id]?.transport = nil
    lease.transport?.preemptMCPInputAndReleaseHeld()
    if let queue = queues[lease.summary.sessionID] {
      for waiting in queue.dropFirst() { waiting.ready.finish() }
    }
  }

  @discardableResult
  mutating func revokeLease(sessionID: UUID? = nil, peerID: UUID? = nil, grantID: UUID? = nil) -> [MCPRDPLeaseSummary] {
    acquisitions = acquisitions.filter { _, entry in
      (sessionID != nil && entry.owner.sessionID != sessionID)
        || (peerID != nil && entry.owner.peerID != peerID)
        || (grantID != nil && entry.grantID != grantID)
    }
    let matching = active.values.compactMap { leases[$0] }.filter {
      (sessionID == nil || $0.summary.sessionID == sessionID)
        && (peerID == nil || $0.summary.peerID == peerID)
        && (grantID == nil || $0.grantID == grantID)
    }
    for lease in matching { release(lease.summary.id) }
    return matching.map(\.summary)
  }

  mutating func clearEpoch(sessionID: UUID, epoch: UUID) {
    if let id = active[sessionID], leases[id]?.summary.epoch == epoch { release(id) }
    if acquisitions[sessionID]?.owner.epoch == epoch { acquisitions[sessionID] = nil }
    leases = leases.filter { $0.value.summary.sessionID != sessionID || $0.value.summary.epoch != epoch }
    actionCounts[SessionEpoch(sessionID: sessionID, epoch: epoch)] = nil
    actions = actions.filter { $0.key.sessionID != sessionID || $0.key.epoch != epoch }
  }

  mutating func expireDueLeases() {
    let now = clock.nowNanoseconds()
    let expired = active.values.filter { leases[$0].map { $0.deadline <= now } ?? false }
    for id in expired { finish(id, state: .expired) }
  }

  mutating func enqueue(sessionID: UUID, id: UUID) throws -> AsyncStream<Void> {
    guard queues[sessionID, default: []].count < 16 else { throw Code.busy }
    let (stream, ready) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
    queues[sessionID, default: []].append(QueueEntry(id: id, ready: ready))
    if queues[sessionID]?.count == 1 { ready.yield(()) }
    return stream
  }

  mutating func dequeueWaiting(sessionID: UUID, id: UUID) -> Bool {
    guard let index = queues[sessionID]?.firstIndex(where: { $0.id == id }), index > 0 else { return false }
    queues[sessionID]?.remove(at: index).ready.finish()
    return true
  }

  mutating func dequeue(sessionID: UUID, id: UUID) {
    guard let index = queues[sessionID]?.firstIndex(where: { $0.id == id }) else { return }
    queues[sessionID]?.remove(at: index).ready.finish()
    if queues[sessionID]?.isEmpty == true {
      queues[sessionID] = nil
    } else if index == 0 {
      queues[sessionID]?.first?.ready.yield(())
    }
  }
}

struct MCPRDPInputRequest {
  typealias Code = MCPRDPInputFailure.Code

  enum Tool: String, CaseIterable {
    case acquire = "rdp_lease_acquire", status = "rdp_lease_status", release = "rdp_lease_release"
    case click = "rdp_click", move = "rdp_move_mouse", scroll = "rdp_scroll", drag = "rdp_drag"
    case key = "rdp_key", type = "rdp_type"

    var isInput: Bool { self != .acquire && self != .status && self != .release }

    private var description: String {
      switch self {
      case .acquire: "Acquire one locally approved supervised RDP control lease."
      case .status: "Read the state of your supervised RDP control lease."
      case .release: "Release your supervised RDP control lease."
      case .click: "Click within a fresh RDP screenshot."
      case .move: "Move the pointer within a fresh RDP screenshot."
      case .scroll: "Scroll at a point in a fresh RDP screenshot."
      case .drag: "Drag between two points in a fresh RDP screenshot."
      case .key: "Send an allowlisted key press to the supervised RDP session."
      case .type: "Type supported Unicode text in the supervised RDP session."
      }
    }

    var definition: MCPToolDefinition {
      let fields = commonFields + (isInput ? fenceFields : []) + toolFields
      return .init(name: rawValue, description: description, inputSchema: [
        "type": "object", "properties": .object(fields.map {
          .init(key: $0.name, value: $0.schema)
        }), "required": .array(fields.filter { $0.fallback == nil }.map { .string($0.name) }),
        "additionalProperties": false,
      ], annotations: .init(readOnlyHint: self == .status, destructiveHint: isInput, openWorldHint: isInput))
    }

    fileprivate var commonFields: [Field] { ["sessionId", "epoch", "grantId"].map(Field.uuid) }
    fileprivate var fenceFields: [Field] {
      ["actionId", "leaseId", "observationId"].map(Field.uuid)
        + [.integer("geometryGeneration"), .integer("contentGeneration"),
           .integer("timeoutMs", min: 1, max: 30_000, fallback: 10_000)]
    }
    fileprivate var toolFields: [Field] {
      let button = Field.choice("button", ["left", "right", "middle"], fallback: "left")
      switch self {
      case .acquire: return [.uuid("actionId"), .integer("durationMs", min: 1, max: 30_000)]
      case .status, .release: return [.uuid("leaseId")]
      case .click: return [.integer("x"), .integer("y"), button, .integer("count", min: 1, max: 2, fallback: 1)]
      case .move: return [.integer("x"), .integer("y")]
      case .scroll:
        return [.integer("x"), .integer("y"), .choice("direction", ["up", "down", "left", "right"]),
                .integer("amount", min: 1, max: 20, fallback: 3)]
      case .drag:
        return ["fromX", "fromY", "toX", "toY"].map { .integer($0) }
          + [button, .integer("steps", min: 1, max: 24, fallback: 12)]
      case .key:
        return [.choice("key", MCPRDPKeyMapper.supportedKeyNames), .init(name: "modifiers", schema: [
          "type": "array", "maxItems": 4, "uniqueItems": true,
          "items": ["type": "string", "enum": .array(MCPRDPKeyMapper.supportedModifiers.map(MCPJSONValue.string))],
        ], fallback: [])]
      case .type: return [.init(name: "text", schema: ["type": "string", "minLength": 1, "maxLength": 4096])]
      }
    }
  }

  fileprivate struct Field {
    let name: String
    let schema: MCPJSONValue
    var fallback: MCPJSONValue?

    static func uuid(_ name: String) -> Self { .init(name: name, schema: ["type": "string", "format": "uuid"]) }
    static func integer(_ name: String, min: Int = 0, max: Int? = nil, fallback: Int? = nil) -> Self {
      var schema: MCPJSONValue = ["type": "integer", "minimum": .number(String(min))]
      if let max { schema = schema.setting("maximum", to: .number(String(max))) }
      return .init(name: name, schema: schema, fallback: fallback.map { .number(String($0)) })
    }
    static func choice(_ name: String, _ values: [String], fallback: String? = nil) -> Self {
      .init(name: name, schema: ["type": "string", "enum": .array(values.map(MCPJSONValue.string))],
            fallback: fallback.map(MCPJSONValue.string))
    }

    func normalize(_ value: MCPJSONValue) throws -> MCPJSONValue {
      switch schema["type"]?.stringValue {
      case "integer":
        guard case .number(let number) = value, let integer = UInt64(number),
              integer >= UInt64(schema["minimum"]?.intValue ?? 0),
              schema["maximum"]?.intValue.map({ integer <= UInt64($0) }) ?? true else { throw Code.invalidRequest }
        return .number(String(integer))
      case "string":
        guard let string = value.stringValue else { throw Code.invalidRequest }
        if schema["format"] == "uuid" {
          guard let uuid = UUID(uuidString: string) else { throw Code.invalidRequest }
          return .string(uuid.uuidString)
        }
        if let choices = schema["enum"]?.arrayValue, !choices.contains(value) {
          throw name == "key" ? Code.unsupportedKey : Code.invalidRequest
        }
      case "array":
        guard let values = value.arrayValue, values.count <= 4,
              values.allSatisfy({ schema["items"]?["enum"]?.arrayValue?.contains($0) == true }),
              Set(values.compactMap(\.stringValue)).count == values.count else { throw Code.invalidRequest }
      default: throw Code.invalidRequest
      }
      return value
    }
  }

  let tool: Tool
  let arguments: MCPJSONValue
  private let keyboardMessages: [RdpHelperMessage]

  var grantID: UUID { uuid("grantId")! }
  var sessionID: UUID { uuid("sessionId")! }
  var epoch: UUID { uuid("epoch")! }
  var actionID: UUID? { uuid("actionId") }
  var leaseID: UUID? { uuid("leaseId") }
  var durationMs: Int { arguments["durationMs"]?.intValue ?? 0 }
  var timeoutMs: Int { arguments["timeoutMs"]?.intValue ?? 10_000 }
  var canonicalPayload: Data { Data((tool.rawValue + arguments.compactText).utf8) }

  init(tool: Tool, arguments: MCPJSONValue) throws {
    let fields = tool.commonFields + (tool.isInput ? tool.fenceFields : []) + tool.toolFields
    guard let members = arguments.objectValue, Set(members.map(\.key)).count == members.count,
          Set(members.map(\.key)).isSubset(of: Set(fields.map(\.name))) else { throw Code.invalidRequest }
    let normalized: MCPJSONValue = try .object(fields.map { field in
      guard let value = arguments[field.name] ?? field.fallback else { throw Code.invalidRequest }
      return .init(key: field.name, value: try field.normalize(value))
    })
    self.tool = tool
    self.arguments = normalized
    do {
      switch tool {
      case .key:
        keyboardMessages = try MCPRDPKeyMapper.keyEvents(
          key: normalized["key"]?.stringValue ?? "",
          modifiers: normalized["modifiers"]?.arrayValue?.compactMap(\.stringValue) ?? []
        ).map { .key(scancode: $0.scancode, isExtended: $0.isExtended, isKeyUp: $0.isKeyUp) }
      case .type:
        keyboardMessages = try MCPRDPKeyMapper.unicodeTypeUnits(for: normalized["text"]?.stringValue ?? "").flatMap {
          [.unicodeKey(codeUnit: $0, isKeyUp: false), .unicodeKey(codeUnit: $0, isKeyUp: true)]
        }
      default: keyboardMessages = []
      }
    } catch let error as MCPRDPKeyError {
      throw Code(rawValue: error.rawValue) ?? .invalidRequest
    }
  }

  private func uuid(_ name: String) -> UUID? { arguments[name]?.stringValue.flatMap(UUID.init(uuidString:)) }

  private func integer(_ name: String) -> UInt64 {
    if case .number(let value) = arguments[name], let integer = UInt64(value) { return integer }
    preconditionFailure("Missing validated RDP integer")
  }

  var geometryGeneration: UInt64 { integer("geometryGeneration") }
  var contentGeneration: UInt64 { integer("contentGeneration") }

  func messages(
    owner: MCPRDPInputLeaseService.Owner, observations: inout MCPRDPObservationService,
    transport: any MCPRDPInputTransport
  ) throws -> (messages: [RdpHelperMessage], observationDeadline: UInt64, observationFence: OSAllocatedUnfairLock<Bool>) {
    let geometry = geometryGeneration
    let content = contentGeneration
    guard let observationID = uuid("observationId"),
          let (observation, observationFence) = observations.validObservationWithFence(
            peerID: owner.peerID, grantID: grantID, sessionID: owner.sessionID, epoch: owner.epoch,
            observationID: observationID, geometryGeneration: geometry, contentGeneration: content
          ),
          let snapshot = transport.latestFrameSnapshot(), snapshot.geometryGeneration == geometry,
          snapshot.contentGeneration == content else { throw Code.staleObservation }
    let observationDeadline = observation.capturedAtMonotonic &+ 2_000_000_000
    if tool == .key || tool == .type { return (keyboardMessages, observationDeadline, observationFence) }

    func point(_ x: String, _ y: String) throws -> (Int, Int) {
      guard let x = Int(exactly: integer(x)), let y = Int(exactly: integer(y)),
            x < observation.width, y < observation.height else { throw Code.invalidRequest }
      return (x * observation.remoteWidth / observation.width, y * observation.remoteHeight / observation.height)
    }
    func pointer(_ point: (Int, Int), _ flags: UInt16 = 0) -> RdpHelperMessage {
      .pointer(x: UInt16(clamping: point.0), y: UInt16(clamping: point.1), buttonFlags: flags)
    }
    let button: (UInt16, UInt16)
    switch arguments["button"]?.stringValue {
    case "right": button = (0x04, 0x08)
    case "middle": button = (0x09, 0x0A)
    default: button = (0x01, 0x02)
    }
    if tool == .drag {
      let start = try point("fromX", "fromY")
      let end = try point("toX", "toY")
      let steps = Int(integer("steps"))
      let moves = (1...steps).map { step in
        pointer(((start.0 * (steps - step) + end.0 * step) / steps,
                 (start.1 * (steps - step) + end.1 * step) / steps))
      }
      return ([pointer(start), pointer(start, button.0)] + moves + [pointer(end, button.1)], observationDeadline, observationFence)
    }

    let at = try point("x", "y")
    let move = pointer(at)
    switch tool {
    case .click:
      let clicks = Array(repeating: [pointer(at, button.0), pointer(at, button.1)],
                         count: Int(integer("count"))).flatMap { $0 }
      return ([move] + clicks, observationDeadline, observationFence)
    case .scroll:
      let flags: UInt16
      switch arguments["direction"]?.stringValue {
      case "up": flags = 0x10
      case "down": flags = 0x20
      case "right": flags = 0x40
      default: flags = 0x80
      }
      let scrolls = Array(repeating: pointer(at, flags), count: Int(integer("amount")))
      return ([move] + scrolls, observationDeadline, observationFence)
    default: return ([move], observationDeadline, observationFence)
    }
  }
}
