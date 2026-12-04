import Foundation

public struct WorkspaceTaskPin: Identifiable, Equatable, Sendable {
  public let id: String
  public let name: String
  public let hostID: String?
  /// A saved directory represents the Terminal + Files arrangement.
  public let remoteDirectory: String?
}

public protocol WorkspaceTaskPinRepository: Sendable {
  func listTaskPins() throws -> [WorkspaceTaskPin]
  func createTaskPin(name: String, hostID: String, remoteDirectory: String?) throws
  func renameTaskPin(id: String, name: String) throws
  func replaceTaskPinHost(id: String, hostID: String) throws
  func deleteTaskPin(id: String) throws
}
