import Foundation

public struct MCPApprovalQueue<Request: Equatable & Sendable>: Sendable {
  public struct Entry: Identifiable, Equatable, Sendable {
    public let id: UUID
    public let peerID: UUID
    public let request: Request
  }

  public private(set) var pending: Entry?
  private var waiting: [Entry] = []

  public init() {}

  @discardableResult
  public mutating func enqueue(peerID: UUID, request: Request, id: UUID = UUID()) -> UUID {
    let entry = Entry(id: id, peerID: peerID, request: request)
    guard pending?.id != id, !waiting.contains(where: { $0.id == id }) else { return id }
    if pending == nil {
      pending = entry
    } else {
      waiting.append(entry)
    }
    return id
  }

  public mutating func resolve(_ id: UUID) -> Entry? {
    guard let entry = pending, entry.id == id else { return nil }
    pending = waiting.isEmpty ? nil : waiting.removeFirst()
    return entry
  }

  public mutating func cancel(id: UUID) -> Entry? {
    if let entry = resolve(id) { return entry }
    guard let index = waiting.firstIndex(where: { $0.id == id }) else { return nil }
    return waiting.remove(at: index)
  }

  public mutating func cancel(peerID: UUID) -> [UUID] {
    var ids = waiting.filter { $0.peerID == peerID }.map(\.id)
    waiting.removeAll { $0.peerID == peerID }
    if let entry = pending, entry.peerID == peerID {
      ids.insert(entry.id, at: 0)
      _ = resolve(entry.id)
    }
    return ids
  }

  public mutating func cancelAll() -> [UUID] {
    let ids = (pending.map { [$0.id] } ?? []) + waiting.map(\.id)
    pending = nil
    waiting.removeAll()
    return ids
  }
}
