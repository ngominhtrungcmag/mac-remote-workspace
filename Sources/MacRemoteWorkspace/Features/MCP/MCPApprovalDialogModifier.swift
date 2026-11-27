import AppKit
import SwiftUI

struct MCPApprovalDialogModifier: ViewModifier {
  let model: MCPAgentViewModel
  @State private var presenterID = UUID()

  func body(content: Content) -> some View {
    let approval = model.approval(for: presenterID)
    content
      .background(ApprovalWindowObserver(model: model, presenterID: presenterID))
      .sheet(item: Binding(get: { approval }, set: { _ in })) { approval in
        VStack(alignment: .leading, spacing: 14) {
          Text(AppLocalization.string("Allow an AI agent to connect?"))
            .font(.headline)
          Text(AppLocalization.format("Program: %1$@", MCPAgentViewModel.displayProgramPath(approval.request.executablePath)))
            .textSelection(.enabled)
          Text(AppLocalization.string("The program path is a local display label. The app verifies the helper’s code signature and CDHash. Session access requires a separate approval."))
            .foregroundStyle(.secondary)
          HStack {
            Spacer()
            Button(AppLocalization.string("Don't allow")) { Task { await model.denyConnection(approval.id) } }
              .keyboardShortcut(.cancelAction)
            Button(AppLocalization.string("Allow for this connection")) { Task { await model.approveConnection(approval.id) } }
          }
        }
        .padding(24)
        .frame(width: 450)
        .interactiveDismissDisabled()
      }
  }
}

private struct ApprovalWindowObserver: NSViewRepresentable {
  let model: MCPAgentViewModel
  let presenterID: UUID

  func makeNSView(context: Context) -> ObserverView {
    ObserverView(model: model, presenterID: presenterID)
  }

  func updateNSView(_ view: ObserverView, context: Context) {}

  static func dismantleNSView(_ view: ObserverView, coordinator: ()) {
    view.observe(nil)
  }

  final class ObserverView: NSView {
    private let model: MCPAgentViewModel
    private let presenterID: UUID
    private weak var observedWindow: NSWindow?
    private var isClosing = false

    init(model: MCPAgentViewModel, presenterID: UUID) {
      self.model = model
      self.presenterID = presenterID
      super.init(frame: .zero)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is unavailable") }

    override func viewDidMoveToWindow() {
      super.viewDidMoveToWindow()
      observe(window)
    }

    func observe(_ window: NSWindow?) {
      let center = NotificationCenter.default
      center.removeObserver(self)
      observedWindow = window
      isClosing = false
      if let window {
        for name in [
          NSWindow.didMiniaturizeNotification, NSWindow.didDeminiaturizeNotification,
          NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification,
          NSWindow.didChangeOcclusionStateNotification, NSWindow.willCloseNotification,
        ] {
          center.addObserver(self, selector: #selector(windowStateChanged(_:)), name: name, object: window)
        }
      }
      reportWindowState()
    }

    @objc private func windowStateChanged(_ notification: Notification) {
      if notification.name == NSWindow.willCloseNotification { isClosing = true }
      reportWindowState()
    }

    private func reportWindowState() {
      // AppKit can attach this view while SwiftUI is updating its hierarchy.
      Task { @MainActor in
        guard let window = observedWindow, !isClosing else {
          model.unmountApprovalPresenter(presenterID)
          return
        }
        model.updateApprovalPresenter(
          id: presenterID,
          isEligible: window.isVisible && !window.isMiniaturized,
          isKey: window.isKeyWindow || window.attachedSheet?.isKeyWindow == true
        )
      }
    }
  }
}
