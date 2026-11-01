import AppKit
import CFreeRDP
import Foundation

// MARK: - Pure helpers (unit-tested)

/// CF_UNICODETEXT <-> String conversion with a hard size cap. Never logs content.
public enum RdpClipboardText {
  public static let cfUnicodeText: UInt32 = 13
  /// Max wire payload (bytes) accepted or produced in either direction.
  public static let maxBytes = 1 << 20

  /// UTF-16LE with trailing NUL; nil if empty or over the cap.
  public static func encode(_ text: String, maxBytes: Int = maxBytes) -> Data? {
    guard !text.isEmpty else { return nil }
    var data = Data()
    data.reserveCapacity(text.utf16.count * 2 + 2)
    for unit in text.utf16 {
      data.append(UInt8(unit & 0xFF))
      data.append(UInt8(unit >> 8))
    }
    data.append(contentsOf: [0, 0])
    return data.count <= maxBytes ? data : nil
  }

  /// Decodes up to the first NUL; nil if over the cap, empty, or not valid UTF-16.
  public static func decode(_ data: Data, maxBytes: Int = maxBytes) -> String? {
    guard data.count <= maxBytes else { return nil }
    var end = data.startIndex
    while end + 1 < data.endIndex, data[end] != 0 || data[end + 1] != 0 { end += 2 }
    guard end > data.startIndex else { return nil }
    return String(data: data[data.startIndex..<end], encoding: .utf16LittleEndian)
  }
}

// MARK: - cliprdr <-> NSPasteboard

/// Plain-text clipboard sync. Not thread-safe except `setActive`: every other member is used
/// only from the RDP thread (channel callbacks and `pollLocalChange`).
/// Remote->local writes happen only while the app is active; ponytail: app-level focus
/// (not per-window), tighten by calling `setActive` from the session view if needed.
final class RdpClipboardBridge: @unchecked Sendable {
  private let activeLock = NSLock()
  private var active = false
  private var observers: [NSObjectProtocol] = []

  private var context: UnsafeMutablePointer<CliprdrClientContext>?
  private var announcedChangeCount = NSPasteboard.general.changeCount
  private var ready = false

  init() {
    let nc = NotificationCenter.default
    observers = [
      nc.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: nil) { [weak self] _ in
        self?.setActive(true)
      },
      nc.addObserver(forName: NSApplication.didResignActiveNotification, object: nil, queue: nil) { [weak self] _ in
        self?.setActive(false)
      },
    ]
    DispatchQueue.main.async { [weak self] in self?.setActive(NSApp?.isActive ?? false) }
  }

  deinit { observers.forEach(NotificationCenter.default.removeObserver) }

  func setActive(_ value: Bool) {
    activeLock.lock()
    active = value
    activeLock.unlock()
  }

  private var isActive: Bool {
    activeLock.lock()
    defer { activeLock.unlock() }
    return active
  }

  // MARK: Channel hookup (RDP thread)

  func attach(_ ctx: UnsafeMutablePointer<CliprdrClientContext>) {
    ctx.pointee.custom = Unmanaged.passUnretained(self).toOpaque()
    ctx.pointee.MonitorReady = { c, _ in
      guard let c, let me = RdpClipboardBridge.bridge(c) else { return 1 }
      return me.monitorReady(c)
    }
    ctx.pointee.ServerFormatList = { c, list in
      guard let c, let list, let me = RdpClipboardBridge.bridge(c) else { return 1 }
      return me.serverFormatList(c, list)
    }
    ctx.pointee.ServerFormatDataRequest = { c, req in
      guard let c, let req, let me = RdpClipboardBridge.bridge(c) else { return 1 }
      return me.serverDataRequest(c, req.pointee.requestedFormatId)
    }
    ctx.pointee.ServerFormatDataResponse = { c, resp in
      guard let c, let resp, let me = RdpClipboardBridge.bridge(c) else { return 1 }
      return me.serverDataResponse(resp)
    }
    context = ctx
  }

  func detach() {
    context?.pointee.custom = nil
    context = nil
    ready = false
  }

  private static func bridge(_ c: UnsafeMutablePointer<CliprdrClientContext>) -> RdpClipboardBridge? {
    c.pointee.custom.map { Unmanaged<RdpClipboardBridge>.fromOpaque($0).takeUnretainedValue() }
  }

  /// Call periodically from the RDP loop; announces new local text to the server.
  func pollLocalChange() {
    guard ready, let context else { return }
    let count = NSPasteboard.general.changeCount
    guard count != announcedChangeCount else { return }
    announcedChangeCount = count
    sendFormatList(context, available: hasLocalText)
  }

  // MARK: Protocol steps

  private func monitorReady(_ c: UnsafeMutablePointer<CliprdrClientContext>) -> UInt32 {
    var general = CLIPRDR_GENERAL_CAPABILITY_SET(
      capabilitySetType: 1, capabilitySetLength: 12, version: 2, generalFlags: 0x2)  // long format names
    let rc: UInt32 = withUnsafeMutablePointer(to: &general) { gp in
      gp.withMemoryRebound(to: CLIPRDR_CAPABILITY_SET.self, capacity: 1) { sets in
        var caps = CLIPRDR_CAPABILITIES(
          common: CLIPRDR_HEADER(msgType: 7, msgFlags: 0, dataLen: 0), cCapabilitiesSets: 1,
          capabilitySets: sets)
        return c.pointee.ClientCapabilities?(c, &caps) ?? 1
      }
    }
    guard rc == 0 else { return rc }
    ready = true
    announcedChangeCount = NSPasteboard.general.changeCount
    return sendFormatList(c, available: hasLocalText)
  }

  private var hasLocalText: Bool { NSPasteboard.general.string(forType: .string)?.isEmpty == false }

  @discardableResult
  private func sendFormatList(_ c: UnsafeMutablePointer<CliprdrClientContext>, available: Bool) -> UInt32 {
    var format = CLIPRDR_FORMAT(formatId: RdpClipboardText.cfUnicodeText, formatName: nil)
    return withUnsafeMutablePointer(to: &format) { fp in
      var list = CLIPRDR_FORMAT_LIST(
        common: CLIPRDR_HEADER(msgType: 2, msgFlags: 0, dataLen: 0),
        numFormats: available ? 1 : 0, formats: available ? fp : nil)
      return c.pointee.ClientFormatList?(c, &list) ?? 1
    }
  }

  private func serverFormatList(
    _ c: UnsafeMutablePointer<CliprdrClientContext>, _ list: UnsafePointer<CLIPRDR_FORMAT_LIST>
  ) -> UInt32 {
    var response = CLIPRDR_FORMAT_LIST_RESPONSE(common: CLIPRDR_HEADER(msgType: 3, msgFlags: 1, dataLen: 0))
    let rc = c.pointee.ClientFormatListResponse?(c, &response) ?? 1
    guard rc == 0, let formats = list.pointee.formats else { return rc }
    let hasText = (0..<Int(list.pointee.numFormats)).contains {
      formats[$0].formatId == RdpClipboardText.cfUnicodeText
    }
    guard hasText else { return 0 }
    var request = CLIPRDR_FORMAT_DATA_REQUEST(
      common: CLIPRDR_HEADER(msgType: 4, msgFlags: 0, dataLen: 4),
      requestedFormatId: RdpClipboardText.cfUnicodeText)
    return c.pointee.ClientFormatDataRequest?(c, &request) ?? 1
  }

  private func serverDataRequest(_ c: UnsafeMutablePointer<CliprdrClientContext>, _ formatId: UInt32) -> UInt32 {
    let data = formatId == RdpClipboardText.cfUnicodeText
      ? NSPasteboard.general.string(forType: .string).flatMap { RdpClipboardText.encode($0) } : nil
    var bytes = [UInt8](data ?? Data())
    return bytes.withUnsafeMutableBufferPointer { buf in
      var response = CLIPRDR_FORMAT_DATA_RESPONSE(
        common: CLIPRDR_HEADER(
          msgType: 5, msgFlags: data == nil ? 2 : 1, dataLen: UInt32(buf.count)),
        requestedFormatData: data == nil ? nil : UnsafePointer(buf.baseAddress))
      return c.pointee.ClientFormatDataResponse?(c, &response) ?? 1
    }
  }

  private func serverDataResponse(_ resp: UnsafePointer<CLIPRDR_FORMAT_DATA_RESPONSE>) -> UInt32 {
    let header = resp.pointee.common
    guard header.msgFlags & 1 != 0, header.dataLen > 0, Int(header.dataLen) <= RdpClipboardText.maxBytes,
      let ptr = resp.pointee.requestedFormatData, isActive,
      let text = RdpClipboardText.decode(Data(bytes: ptr, count: Int(header.dataLen)))
    else { return 0 }  // dropped: failed, empty, oversized, invalid, or window not active
    let pb = NSPasteboard.general
    pb.clearContents()
    pb.setString(text, forType: .string)
    announcedChangeCount = pb.changeCount  // don't echo the remote text back
    return 0
  }
}
