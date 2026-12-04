import AppCore
import AppKit
import SwiftTerm
import SwiftUI

/// VT100/xterm emulator for an SSH PTY (SwiftTerm).
/// Remote-initiated side effects are denied: OSC 52 clipboard writes and OSC 8 link opens are ignored.
struct SSHTerminalView: NSViewRepresentable {
  let viewModel: SSHSessionViewModel
  /// True while the session is running; focus moves to the terminal on the transition.
  var isActive = false
  var isPaneFocused = true
  var focusRequest = 0
  @Environment(\.colorScheme) private var colorScheme
  @AppStorage("terminalFontSize") private var fontSize = 13.0
  @AppStorage("terminalColorTheme") private var colorTheme: TerminalColorTheme = .system
  @AppStorage("terminalFontFamily") private var fontFamily: TerminalFontFamily = .system
  @AppStorage("terminalCursorStyle") private var cursorStyle: TerminalCursorStyle = .blinkBlock
  @AppStorage("terminalOptionAsMeta") private var optionAsMeta = true

  func makeCoordinator() -> Coordinator { Coordinator(viewModel: viewModel) }

  func makeNSView(context: Context) -> TerminalView {
    let view = TerminalView(frame: .zero)
    view.terminalDelegate = context.coordinator
    view.setAccessibilityLabel(AppLocalization.format("SSH terminal for %1$@", String(describing: viewModel.host.displayName)))
    viewModel.terminalFeed = { [weak view] bytes in view?.feed(byteArray: bytes[...]) }
    viewModel.terminalReset = { [weak view] in view?.getTerminal().resetToInitialState() }
    viewModel.terminalBufferText = { [weak view] in
      guard let view else { return "" }
      return String(decoding: view.getTerminal().getBufferAsData(), as: UTF8.self)
    }
    viewModel.terminalScrollToPosition = { [weak view] position in
      guard let view else { return }
      let terminal = view.getTerminal()
      let data = terminal.getBufferAsData()
      let lineCount = data.reduce(0) { $0 + ($1 == 10 ? 1 : 0) }
      let maxScroll = max(0, lineCount - terminal.rows)
      let adjusted = maxScroll > 0 ? min(1, position * Double(max(0, lineCount - 1)) / Double(maxScroll)) : 0
      view.scroll(toPosition: adjusted)
    }
    return view
  }

  func updateNSView(_ nsView: TerminalView, context: Context) {
    if context.coordinator.colorTheme != colorTheme || context.coordinator.colorScheme != colorScheme {
      if let palette = colorTheme.ansiPalette { nsView.installColors(palette) }
      else if context.coordinator.colorTheme != nil && context.coordinator.colorTheme != .system {
        nsView.installColors(TerminalColorTheme.defaultPalette)
      }
      nsView.nativeBackgroundColor = colorTheme.backgroundColor(for: colorScheme)
      nsView.nativeForegroundColor = colorTheme.foregroundColor(for: colorScheme)
      nsView.caretColor = colorTheme.caretColor(for: colorScheme)
      context.coordinator.colorTheme = colorTheme
      context.coordinator.colorScheme = colorScheme
    }
    nsView.optionAsMetaKey = optionAsMeta
    if context.coordinator.cursorStyle != cursorStyle {
      context.coordinator.cursorStyle = cursorStyle
      nsView.getTerminal().setCursorStyle(cursorStyle.swiftTerm)
    }
    if context.coordinator.fontFamily != fontFamily || nsView.font.pointSize != fontSize {
      nsView.font = fontFamily.nsFont(size: fontSize)
      context.coordinator.fontFamily = fontFamily
    }
    let coordinator = context.coordinator
    let focusRequested = coordinator.focusRequest != focusRequest
    if !isPaneFocused {
      coordinator.focusTask?.cancel()
      coordinator.isActive = false
      if let window = nsView.window, window.firstResponder === nsView {
        window.makeFirstResponder(nil)
      }
    } else if focusRequested || coordinator.isActive != isActive {
      coordinator.focusTask?.cancel()
      coordinator.focusRequest = focusRequest
      coordinator.isActive = isActive
      if isActive || focusRequested {
        coordinator.focusTask = Task { @MainActor [weak nsView] in
          guard !Task.isCancelled, let nsView else { return }
          nsView.window?.makeFirstResponder(nsView)
        }
      }
    }
  }

  static func dismantleNSView(_ nsView: TerminalView, coordinator: Coordinator) {
    coordinator.focusTask?.cancel()
    let vm = coordinator.viewModel
    Task { @MainActor in
      vm.terminalFeed = nil
      vm.terminalReset = nil
      vm.terminalBufferText = nil
      vm.terminalScrollToPosition = nil
    }
  }

  @MainActor
  final class Coordinator: NSObject, @preconcurrency TerminalViewDelegate {
    let viewModel: SSHSessionViewModel
    var isActive = false
    var focusRequest = 0
    var focusTask: Task<Void, Never>?
    var colorTheme: TerminalColorTheme?
    var colorScheme: ColorScheme?
    var fontFamily: TerminalFontFamily?
    var cursorStyle: TerminalCursorStyle?
    init(viewModel: SSHSessionViewModel) { self.viewModel = viewModel }

    func send(source: TerminalView, data: ArraySlice<UInt8>) { viewModel.sendRaw(data) }
    func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) {
      guard newCols > 0, newRows > 0, newCols <= Int(UInt16.max), newRows <= Int(UInt16.max) else { return }
      viewModel.resize(rows: UInt16(newRows), columns: UInt16(newCols))
    }
    func setTerminalTitle(source: TerminalView, title: String) {}
    func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}
    func scrolled(source: TerminalView, position: Double) {}
    func rangeChanged(source: TerminalView, startY: Int, endY: Int) {}
    /// Reached only on user Cmd-click: open validated http/https after showing the full URL.
    func requestOpenLink(source: TerminalView, link: String, params: [String: String]) {
      guard let url = TerminalSecurityPolicy.validatedLinkURL(link) else { return }
      let alert = NSAlert()
      alert.messageText = AppLocalization.string("Open link from remote terminal?")
      alert.informativeText = url.absoluteString
      alert.addButton(withTitle: AppLocalization.string("Cancel"))
      alert.addButton(withTitle: AppLocalization.string("Open"))
      if alert.runModal() == .alertSecondButtonReturn { NSWorkspace.shared.open(url) }
    }
    func clipboardCopy(source: TerminalView, content: Data) {
      guard TerminalSecurityPolicy.allowsRemoteClipboardWrite else { return }  // OSC 52 denied
    }
  }
}

enum TerminalCursorStyle: String, CaseIterable, Identifiable {
  case blinkBlock = "Block (blinking)", steadyBlock = "Block"
  case blinkBar = "Bar (blinking)", steadyBar = "Bar"
  case blinkUnderline = "Underline (blinking)", steadyUnderline = "Underline"
  var id: String { rawValue }
  var localizedTitle: String { AppLocalization.string(rawValue) }

  var swiftTerm: CursorStyle {
    switch self {
    case .blinkBlock: .blinkBlock
    case .steadyBlock: .steadyBlock
    case .blinkBar: .blinkBar
    case .steadyBar: .steadyBar
    case .blinkUnderline: .blinkUnderline
    case .steadyUnderline: .steadyUnderline
    }
  }
}

// Preview omitted: SSHTerminalView requires a live SSH session.
