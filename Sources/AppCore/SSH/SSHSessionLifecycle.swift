import Foundation

/// Exponential backoff for manual/automatic reconnect attempts (TC-024). Pure and clock-injected.
public struct SSHReconnectBackoff: Sendable, Equatable {
  public let base: TimeInterval
  public let cap: TimeInterval
  /// Fraction (0...1) of each delay that may be randomly shaved off; 0 disables jitter (FR-027).
  public let jitter: Double
  public private(set) var consecutiveFailures = 0
  public private(set) var notBefore: Date?

  public init(base: TimeInterval = 1, cap: TimeInterval = 30, jitter: Double = 0) {
    self.jitter = min(1, max(0, jitter))
    self.base = max(0.001, base)
    self.cap = max(self.base, cap)
  }

  /// `sample` is a uniform value in 0..<1; the delay lands in [d * (1 - jitter), d] with d capped at `cap`.
  public func delay(afterFailures n: Int, sample: Double = 0) -> TimeInterval {
    guard n > 0 else { return 0 }
    let d = min(cap, base * pow(2, Double(min(n - 1, 30))))
    return d * (1 - jitter * min(1, max(0, sample)))
  }

  /// Seconds the caller must still wait before another attempt (0 = allowed now).
  public func remaining(now: Date = Date()) -> TimeInterval {
    guard let notBefore else { return 0 }
    return max(0, notBefore.timeIntervalSince(now))
  }

  public mutating func recordFailure(now: Date = Date(), sample: Double = .random(in: 0..<1)) {
    consecutiveFailures += 1
    notBefore = now.addingTimeInterval(delay(afterFailures: consecutiveFailures, sample: sample))
  }

  /// ssh exits 255 for connect/auth errors (reported only after launch, so launch alone is not "connected"):
  /// count those as failures; any other exit means the session ran, so clear the throttle.
  public mutating func recordTermination(exitCode: Int32?, now: Date = Date(), sample: Double = .random(in: 0..<1)) {
    if exitCode == 255 { recordFailure(now: now, sample: sample) } else { reset() }
  }

  /// Successful connection or explicit user cancel clears the throttle.
  public mutating func reset() {
    consecutiveFailures = 0
    notBefore = nil
  }
}

/// SQLite restoration accepts identifiers and ordering only (US-014 / FR-012 / SEC-T07).
public struct SSHRestoredSessionTab: Sendable, Equatable {
  public let id: String
  public let workspaceID: String
  public let hostID: String
  public let tabOrder: Int
  public let updatedAt: String
}

/// Keeps existing pane layouts while providing a versioned, metadata-only SQLite fallback.
public final class SSHSessionTabRestoration: Sendable {
  private let repository: SQLiteHostRepository
  private let layouts: SSHSessionRestoreStore

  public init(repository: SQLiteHostRepository, layouts: SSHSessionRestoreStore) {
    self.repository = repository
    self.layouts = layouts
  }

  public func load(hostID: String) throws -> SSHSessionPlaceholder? {
    let tabs = try repository.loadRestoredSessionTabs().filter { $0.hostID == hostID }
    if let layout = layouts.load().first(where: { $0.hostID == hostID }) { return layout }
    guard !tabs.isEmpty else { return nil }
    return SSHSessionPlaceholder(hostID: hostID, tabCount: tabs.count)
  }

  public func save(_ layout: SSHSessionPlaceholder) throws {
    try repository.saveRestoredSessionTabs(
      hostID: layout.hostID, tabIDs: (0..<layout.tabCount).map { "\(layout.hostID):\($0)" })
    try layouts.save(layout)
  }
}

/// Persisted placeholder for a session tab. Holds no credentials, output or commands (FR-012).
public struct SSHSessionPlaceholder: Codable, Sendable, Equatable {
  public let hostID: String
  public let tabCount: Int
  public let selectedTabIndex: Int
  public let schemaVersion: Int
  public let paneLayouts: [SSHPaneLayout]

  public init(hostID: String, tabCount: Int, selectedTabIndex: Int = 0, paneLayouts: [SSHPaneLayout] = []) {
    self.hostID = hostID
    self.tabCount = min(8, max(1, tabCount))
    self.selectedTabIndex = min(self.tabCount - 1, max(0, selectedTabIndex))
    self.schemaVersion = 2
    var used = Set<UUID>()
    self.paneLayouts = (0..<self.tabCount).map { index in
      var layout = paneLayouts.indices.contains(index) ? paneLayouts[index] : SSHPaneLayout()
      if !used.isDisjoint(with: layout.paneIDs) { layout = layout.reidentified() }
      used.formUnion(layout.paneIDs)
      return layout
    }
  }

  private enum CodingKeys: String, CodingKey { case hostID, tabCount, selectedTabIndex, schemaVersion, paneLayouts }

  public init(from decoder: Decoder) throws {
    let values = try decoder.container(keyedBy: CodingKeys.self)
    var layouts: [SSHPaneLayout] = []
    if var entries = try? values.nestedUnkeyedContainer(forKey: .paneLayouts) {
      while !entries.isAtEnd && layouts.count < SSHSessionRestoreStore.maxTabs {
        guard let layout = try? entries.decode(SSHPaneLayout.self) else { break }
        layouts.append(layout)
      }
    }
    self.init(
      hostID: try values.decode(String.self, forKey: .hostID),
      tabCount: try values.decode(Int.self, forKey: .tabCount),
      selectedTabIndex: (try? values.decode(Int.self, forKey: .selectedTabIndex)) ?? 0,
      paneLayouts: layouts
    )
  }
}

/// Stores workspace session layout. Restored sessions are always unconnected; nothing is replayed.
public final class SSHSessionRestoreStore: @unchecked Sendable {
  public static let maxTabs = 8
  private let url: URL
  private let lock = NSRecursiveLock()

  public init(url: URL) { self.url = url }

  public static var defaultURL: URL {
    (FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
      ?? URL(fileURLWithPath: NSTemporaryDirectory()))
      .appendingPathComponent("MacRemoteWorkspace/session-layout.json")
  }

  public func load() -> [SSHSessionPlaceholder] {
    lock.lock(); defer { lock.unlock() }
    guard let data = try? Data(contentsOf: url),
      let items = try? JSONDecoder().decode([SSHSessionPlaceholder].self, from: data)
    else { return [] }  // corrupt/missing file degrades to empty layout
    return items.filter { !$0.hostID.isEmpty }
      .map {
        let count = min(Self.maxTabs, max(1, $0.tabCount))
        return SSHSessionPlaceholder(hostID: $0.hostID, tabCount: count, selectedTabIndex: min(count - 1, max(0, $0.selectedTabIndex)), paneLayouts: $0.paneLayouts)
      }
  }

  public func tabCount(forHost hostID: String) -> Int {
    load().first { $0.hostID == hostID }?.tabCount ?? 1
  }

  public func save(hostID: String, tabCount: Int, selectedTabIndex: Int = 0, paneLayouts: [SSHPaneLayout] = []) {
    try? save(SSHSessionPlaceholder(hostID: hostID, tabCount: tabCount,
      selectedTabIndex: selectedTabIndex, paneLayouts: paneLayouts))
  }

  public func save(_ layout: SSHSessionPlaceholder) throws {
    lock.lock(); defer { lock.unlock() }
    var items = load().filter { $0.hostID != layout.hostID }
    if !layout.hostID.isEmpty { items.append(layout) }
    try FileManager.default.createDirectory(
      at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
    try JSONEncoder().encode(items).write(to: url, options: .atomic)
  }
}


/// The visual order of leaves is also the keyboard focus order.
public struct SSHPaneLayout: Codable, Equatable, Sendable {
  public enum Orientation: String, Codable, Sendable { case horizontal, vertical }
  public indirect enum Node: Equatable, Sendable {
    case pane(UUID)
    case split(Orientation, Node, Node)
  }

  public private(set) var root: Node = .pane(UUID())
  public var paneIDs: [UUID] { leaves(root) }
  public var paneCount: Int { paneIDs.count }

  public mutating func split(_ pane: UUID, orientation: Orientation) -> UUID? {
    guard paneCount < 4, paneIDs.contains(pane) else { return nil }
    let id = UUID()
    func replacing(_ node: Node) -> Node {
      switch node {
      case .pane(let existing): return existing == pane ? .split(orientation, node, .pane(id)) : node
      case .split(let direction, let first, let second): return .split(direction, replacing(first), replacing(second))
      }
    }
    root = replacing(root)
    return id
  }

  public mutating func close(_ pane: UUID) -> UUID? {
    let ids = paneIDs
    guard let index = ids.firstIndex(of: pane), ids.count > 1 else { return nil }
    func removing(_ node: Node) -> Node? {
      switch node {
      case .pane(let id): return id == pane ? nil : node
      case .split(let direction, let first, let second):
        let a = removing(first), b = removing(second)
        if let a, let b { return .split(direction, a, b) }
        return a ?? b
      }
    }
    root = removing(root)!
    let remaining = paneIDs
    return remaining[min(index, remaining.count - 1)]
  }

  public func adjacent(to pane: UUID, offset: Int) -> UUID? {
    let ids = paneIDs
    guard let index = ids.firstIndex(of: pane), !ids.isEmpty else { return nil }
    return ids[((index + offset % ids.count) % ids.count + ids.count) % ids.count]
  }

  private func leaves(_ node: Node) -> [UUID] {
    switch node {
    case .pane(let id): return [id]
    case .split(_, let first, let second): return leaves(first) + leaves(second)
    }
  }

  fileprivate func reidentified() -> Self {
    func replace(_ node: Node) -> Node {
      switch node {
      case .pane: return .pane(UUID())
      case .split(let direction, let first, let second): return .split(direction, replace(first), replace(second))
      }
    }
    var result = Self()
    result.root = replace(root)
    return result
  }

  public init() {}

  // A bounded preorder stream avoids recursively decoding an untrusted tree.
  private struct Entry: Codable {
    var pane: UUID?
    var split: Orientation?
  }

  public init(from decoder: Decoder) throws {
    guard var values = try? decoder.unkeyedContainer() else { return }
    var entries: [Entry] = []
    while !values.isAtEnd && entries.count < 7 {
      guard let entry = try? values.decode(Entry.self) else { break }
      entries.append(entry)
    }
    var index = 0
    var seen = Set<UUID>()
    func read(depth: Int) -> Node {
      guard index < entries.count, seen.count < 4 else { return .pane(UUID()) }
      let entry = entries[index]
      index += 1
      if let direction = entry.split, depth < 3, seen.count < 3 {
        let first = read(depth: depth + 1)
        let second = read(depth: depth + 1)
        return .split(direction, first, second)
      }
      let id = entry.pane.flatMap { seen.contains($0) ? nil : $0 } ?? UUID()
      seen.insert(id)
      return .pane(id)
    }
    root = read(depth: 0)
    // Invalid streams can exhaust the leaf budget inside a nested split.
    var retained = Set<UUID>()
    func clamp(_ node: Node) -> Node? {
      switch node {
      case .pane(let id):
        guard retained.count < 4, retained.insert(id).inserted else { return nil }
        return node
      case .split(let direction, let first, let second):
        let a = clamp(first), b = clamp(second)
        if let a, let b { return .split(direction, a, b) }
        return a ?? b
      }
    }
    root = clamp(root) ?? .pane(UUID())
  }

  public func encode(to encoder: Encoder) throws {
    var values = encoder.unkeyedContainer()
    func write(_ node: Node) throws {
      switch node {
      case .pane(let id): try values.encode(Entry(pane: id))
      case .split(let direction, let first, let second):
        try values.encode(Entry(split: direction))
        try write(first)
        try write(second)
      }
    }
    try write(root)
  }
}
