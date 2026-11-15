import Foundation

/// Stateful Windows App macOS shortcuts; delayed Command avoids opening Start for copy/paste.
public struct RdpKeyboardInput {
  private var modifiers: Set<UInt16> = []
  private var keys: [UInt16: RdpKeyboardEvent] = [:]
  private var shortcuts: Set<UInt16> = []
  private var remoteModifiers: [UInt16: RdpKeyboardEvent] = [:]
  private var windowsCommand = false
  private var commandUsed = false
  /// Keys pressed while Command was held; AppKit never sends their keyUp.
  private var commandKeys: Set<UInt16> = []
  private static let commands: Set<UInt16> = [0x37, 0x36]
  private static let shortcutKeys: Set<UInt16> = [0x08, 0x07, 0x09, 0x00, 0x06, 0x03, 0x0D]

  public init() {}

  public static func isCommandShortcut(_ key: UInt16) -> Bool {
    shortcutKeys.contains(key)
  }

  public mutating func modifierChanged(_ key: UInt16) -> [RdpKeyboardEvent] {
    modifierChanged(key, isDown: !modifiers.contains(key))
  }

  public mutating func modifierChanged(_ key: UInt16, isDown: Bool) -> [RdpKeyboardEvent] {
    let wasPressed = modifiers.contains(key)
    guard wasPressed != isDown else { return [] }
    if Self.commands.contains(key), !wasPressed, modifiers.isDisjoint(with: Self.commands) {
      commandUsed = false
    }
    if isDown { modifiers.insert(key) } else { modifiers.remove(key) }
    var tap: [RdpKeyboardEvent] = []
    if Self.commands.contains(key), wasPressed, !commandUsed,
      let event = RdpScancodeMapper.mapMacKeyCode(key) {
      tap = [event, event.released]
      commandUsed = true
    }
    var released: [RdpKeyboardEvent] = []
    if modifiers.isDisjoint(with: Self.commands) {
      windowsCommand = false
      for k in commandKeys.sorted() {
        if let event = keys.removeValue(forKey: k) { released.append(event.released) }
        shortcuts.remove(k)
      }
      commandKeys.removeAll()
    }
    return tap + released + syncModifiers()
  }

  public mutating func keyDown(_ key: UInt16) -> [RdpKeyboardEvent] {
    guard let event = RdpScancodeMapper.mapMacKeyCode(key) else { return [] }
    if keys[key] == nil, !modifiers.isDisjoint(with: Self.commands) {
      commandUsed = true
      commandKeys.insert(key)
      if Self.isCommandShortcut(key) {
        shortcuts.insert(key)
      } else {
        windowsCommand = true
      }
    }
    let changes = syncModifiers()
    keys[key] = event
    return changes + [event]
  }

  public mutating func keyUp(_ key: UInt16) -> [RdpKeyboardEvent] {
    guard let event = keys.removeValue(forKey: key) else { return [] }
    shortcuts.remove(key)
    commandKeys.remove(key)
    return [event.released] + syncModifiers()
  }

  public mutating func releaseAll() -> [RdpKeyboardEvent] {
    let events = keys.sorted { $0.key < $1.key }.map { $0.value.released }
      + remoteModifiers.sorted { $0.key < $1.key }.map { $0.value.released }
    self = Self()
    return events
  }

  private mutating func syncModifiers() -> [RdpKeyboardEvent] {
    var desired = modifiers.subtracting(Self.commands)
    if !shortcuts.isEmpty { desired.insert(0x3B) }
    if windowsCommand, shortcuts.isEmpty { desired.formUnion(modifiers.intersection(Self.commands)) }
    var events: [RdpKeyboardEvent] = []
    for key in remoteModifiers.keys.sorted() where !desired.contains(key) {
      if let event = remoteModifiers.removeValue(forKey: key) { events.append(event.released) }
    }
    for key in desired.sorted() where remoteModifiers[key] == nil {
      if let event = RdpScancodeMapper.mapMacKeyCode(key) {
        remoteModifiers[key] = event
        events.append(event)
      }
    }
    return events
  }
}

private extension RdpKeyboardEvent {
  var released: Self {
    Self(scancode: scancode, isExtended: isExtended, isKeyUp: true)
  }
}
