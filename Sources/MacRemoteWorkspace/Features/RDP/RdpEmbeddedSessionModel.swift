import AppCore
import SwiftUI

struct RdpScreenCaptureBundle: Sendable, Equatable {
  let document: RdpScreenDocument
  let image: AIImageAttachment?
  let capturedAt: Date
  let regionOfInterest: CGRect?
  let resolutionDescription: String
}

@MainActor
final class RdpEmbeddedSessionModel: ObservableObject {
  @Published private(set) var state: NativeRdpSessionState = .idle
  @Published private(set) var inputPolicy: RdpInputPolicy
  @Published private(set) var hasReceivedFrame = false
  @Published private(set) var firstFrameTimedOut = false
  @Published private(set) var renderError: String?
  @Published private(set) var clipboardStatus: String?
  @Published private(set) var clipboardBusy = false
  @Published private(set) var frameRevision: UInt64 = 0

  var isViewOnly: Bool { inputPolicy.isViewOnly }

  private(set) var session: NativeRdpSession?
  private let tunnel: RdpSessionTunnel?
  private var tunnelHandle: (any RdpSSHTunnelHandle)?
  private var connectTask: Task<Void, Never>?
  private let connect: (NativeRdpSession) async throws -> Void
  private let onSessionState: (NativeRdpSessionState) -> Void
  private let renderer: RdpMetalRenderer
  private let uploader: RdpFrameUploader
  private weak var hostView: RdpMetalHostingView?
  private var started = false
  private var stopped = false
  private var firstFrameTimeout: Task<Void, Never>?
  private var requestedResolution: RdpDisplayResolution?
  private let frameSnapshot = CoalescedFrameSnapshot()
  private var ocrTask: Task<RdpScreenCaptureBundle, Error>?
  private var captureRequestGeneration: UInt64 = 0
  @Published private(set) var rdpSessionToken = UUID().uuidString
  @Published private(set) var captureSessionResetToken = 0
  var onCaptureSessionReset: (() -> Void)?
  var connectionStateLabel: String {
    state == .connected ? AppLocalization.string("Connected") : AppLocalization.string("Disconnected")
  }
  var currentResolutionDescription: String? {
    frameSnapshot.read().map { "\($0.frame.width)×\($0.frame.height)" }
  }
  private var sessionGeneration: UInt64 = 0
  private let ocrProvider: any RdpFrameOCRProviding

  var connectedSession: NativeRdpSession? {
    guard !stopped, let session, session.state == .connected else { return nil }
    return session
  }

  init(session: NativeRdpSession? = nil, renderer: RdpMetalRenderer, ocrProvider: any RdpFrameOCRProviding = RdpFrameOCRService(), onSessionState: @escaping (NativeRdpSessionState) -> Void, tunnel: RdpSessionTunnel? = nil,
       connect: @escaping (NativeRdpSession) async throws -> Void = { try await $0.connect() }) {
    self.connect = connect
    self.tunnel = tunnel
    self.ocrProvider = ocrProvider
    self.onSessionState = onSessionState
    self.session = session
    self.renderer = renderer
    self.inputPolicy = session?.inputPolicy ?? .interactive
    self.uploader = RdpFrameUploader(renderer: renderer)
    installInputCallbacks()
  }

  private func installInputCallbacks() {
    guard let sessionBox = session else { return }
    let holder = hostViewBox
    sessionBox.onReleaseHeldInput = { [holder] in
      if Thread.isMainThread {
        MainActor.assumeIsolated {
          holder.view?.releasePressedInput()
        }
      } else {
        Task { @MainActor [holder] in
          holder.view?.releasePressedInput()
        }
      }
    }
    sessionBox.onInputPolicyChange = { [weak self] policy in
      if Thread.isMainThread {
        MainActor.assumeIsolated {
          guard let self, !self.stopped else { return }
          self.inputPolicy = policy
          self.hostView?.setViewOnly(policy.isViewOnly)
        }
      } else {
        Task { @MainActor [weak self] in
          guard let self, !self.stopped else { return }
          guard let currentPolicy = self.session?.inputPolicy else { return }
          self.inputPolicy = currentPolicy
          self.hostView?.setViewOnly(currentPolicy.isViewOnly)
        }
      }
    }
  }

  private let hostViewBox = WeakHostViewBox()

  func bindHostView(_ view: RdpMetalHostingView) {
    hostView = view
    hostViewBox.view = view
    let currentPolicy = session?.inputPolicy ?? inputPolicy
    if inputPolicy != currentPolicy { inputPolicy = currentPolicy }
    view.setViewOnly(currentPolicy.isViewOnly)
  }

  func toggleViewOnly() {
    setViewOnly(!isViewOnly)
  }

  func setViewOnly(_ viewOnly: Bool) {
    guard let session else { return }
    session.setViewOnly(viewOnly)
    inputPolicy = session.inputPolicy
    hostView?.setViewOnly(session.isViewOnly)
  }

  func start() {
    guard !started, !stopped else { return }
    started = true
    if let error = renderer.availabilityError {
      renderError = error.localizedDescription
      return
    }

    let tunnel = tunnel
    if tunnel != nil { update(.resolving) }
    connectTask = Task { [weak self] in
      do {
        if let tunnel {
          let handle = try await tunnel.coordinator.startTunnel(
            bastion: tunnel.bastion, targetHost: tunnel.targetHost, targetPort: tunnel.targetPort,
            targetHostID: tunnel.targetHostID, knownHostsURL: tunnel.knownHostsURL)
          guard let self, !Task.isCancelled, !stopped else {
            await Task.detached { handle.stop() }.value
            return
          }
          tunnelHandle = handle
          let session = tunnel.makeSession((handle.localHost, handle.localPort))
          self.session = session
          AppLifecycle.shared.register(session)
          installInputCallbacks()
          inputPolicy = session.inputPolicy
        }
        guard !Task.isCancelled, let connect = self?.connect, let session = self?.session else { return }
        self?.installConnectionCallbacks(session)
        try await connect(session)
      } catch is CancellationError {
        self?.stopTunnel()
      } catch let error as RdpSessionError {
        self?.fail(error)
      } catch {
        self?.fail(.protocolViolation(tunnel == nil ? error.localizedDescription : AppLocalization.string("Could not start or connect through the SSH bastion.")))
      }
    }
  }

  private func installConnectionCallbacks(_ session: NativeRdpSession) {
    session.onClipboardStatus = { [weak self] message, busy in
      Task { @MainActor [weak self] in
        guard let self, !self.stopped else { return }
        self.clipboardStatus = message
        self.clipboardBusy = busy
      }
    }
    let uploader = uploader
    let onFrameUploaded: @Sendable (String?) -> Void = { [weak model = self] error in
      Task { @MainActor [weak model] in model?.frameUploaded(error: error) }
    }
    let snapshot = frameSnapshot
    let installFrameCallback: @Sendable () -> Void = { [weak session] in
      let generation = snapshot.start()
      session?.onFrameReady = { frame in
        snapshot.store(frame, generation: generation)
        uploader.upload(frame, onUpdate: onFrameUploaded)
      }
    }
    installFrameCallback()
    session.onStateChange = { [weak self] state in
      switch state {
      case .connected: installFrameCallback()
      case .disconnected, .failed, .interrupted: snapshot.stop()
      default: break
      }
      Task { @MainActor [weak self] in self?.update(state) }
    }
  }

  private func stopTunnel() {
    guard let handle = tunnelHandle else { return }
    tunnelHandle = nil
    Task.detached { handle.stop() }
  }

  isolated deinit {
    connectTask?.cancel()
    if let handle = tunnelHandle { Task.detached { handle.stop() } }
    if let session { Task { await session.disconnect() } }
  }

  func stop() {
    guard !stopped else { return }
    stopped = true
    connectTask?.cancel()
    stopTunnel()
    frameSnapshot.stop(permanently: true)
    resetCaptureSession()
    firstFrameTimeout?.cancel()
    session?.onStateChange = nil
    session?.onInputPolicyChange = nil
    session?.onReleaseHeldInput = nil
    session?.onFrameReady = nil
    session?.onClipboardStatus = nil
    session?.setClipboardFocused(false)
    uploader.clear()
    if let session { Task { await session.disconnect() } }
  }

  func cancelOCR() { cancelPendingCapture() }

  func cancelPendingCapture() {
    captureRequestGeneration &+= 1
    ocrTask?.cancel()
    ocrTask = nil
  }

  func resetCaptureSession() {
    cancelPendingCapture()
    sessionGeneration &+= 1
    frameSnapshot.clear()
    rdpSessionToken = UUID().uuidString
    captureSessionResetToken &+= 1
    onCaptureSessionReset?()
  }

  func captureScreenForAI(region: CGRect? = nil, includeImage: Bool = false,
                          redactPII: Bool = false) async throws -> RdpScreenCaptureBundle {
    guard let snapshot = frameSnapshot.read() else { throw RdpFrameOCRError.noFrameAvailable }
    cancelPendingCapture()
    let frame = snapshot.frame
    let session = sessionGeneration
    let request = captureRequestGeneration
    let provider = ocrProvider
    let capturedAt = Date()
    let task = Task.detached {
      let document = try await provider.recognizeDocument(in: frame,
        options: .init(regionOfInterest: region, redactPII: redactPII))
      try Task.checkCancellation()
      let image = includeImage ? AIImageAttachment(encoded: try RdpFrameImageEncoder.encode(frame, regionOfInterest: region)) : nil
      return RdpScreenCaptureBundle(document: document, image: image, capturedAt: capturedAt,
        regionOfInterest: region, resolutionDescription: "\(frame.width)×\(frame.height)")
    }
    ocrTask = task
    defer { if request == captureRequestGeneration { ocrTask = nil } }
    let result = await withTaskCancellationHandler { await task.result } onCancel: { task.cancel() }
    guard !Task.isCancelled, session == sessionGeneration, request == captureRequestGeneration,
          frameSnapshot.isCurrent(snapshot.generation) else { throw RdpFrameOCRError.cancelled }
    return try result.get()
  }

  func captureScreenTextForAI() async throws -> RdpFrameOCRResult {
    let document = try await captureScreenForAI().document
    return .init(redactedText: document.plainText, lineCount: document.lineCount,
      wasTruncated: document.wasTruncated, hadRedactions: document.hadRedactions, document: document)
  }

  func fail(_ error: RdpSessionError) {
    guard !stopped else { return }
    frameSnapshot.stop()
    update(.failed(error: error))
  }

  func updateResolution(_ resolution: RdpDisplayResolution) {
    requestedResolution = resolution
    if state == .connected { session?.updateResolution(resolution) }
  }

  private func update(_ state: NativeRdpSessionState) {
    guard !stopped else { return }
    self.state = state
    switch state {
    case .disconnected, .failed, .interrupted:
      stopTunnel()
      resetCaptureSession()
    default: break
    }
    if state != .connected { session?.onReleaseHeldInput?() }
    onSessionState(state)
    if state == .connected, let requestedResolution {
      session?.updateResolution(requestedResolution)
    }
    guard state == .connected, !hasReceivedFrame else {
      firstFrameTimeout?.cancel()
      firstFrameTimedOut = false
      return
    }
    firstFrameTimeout?.cancel()
    firstFrameTimeout = Task { [weak self] in
      try? await Task.sleep(nanoseconds: 15_000_000_000)
      guard !Task.isCancelled, let self, !self.stopped,
        self.state == .connected, !self.hasReceivedFrame
      else { return }
      self.firstFrameTimedOut = true
    }
  }

  private func frameUploaded(error: String?) {
    guard !stopped else { return }
    if let error {
      renderError = error
    } else {
      hasReceivedFrame = true
      firstFrameTimedOut = false
      firstFrameTimeout?.cancel()
      frameRevision &+= 1
      renderError = nil
    }
  }
}

// The lock protects session identity and the single retained CPU frame together.
final class CoalescedFrameSnapshot: @unchecked Sendable {
  private let lock = NSLock()
  private var generation: UInt64 = 0
  private var acceptingFrames = false
  private var terminated = false
  private var latest: RdpFramebuffer?

  func start() -> UInt64 {
    lock.withLock {
      guard !terminated else { return generation }
      generation &+= 1
      acceptingFrames = true
      latest = nil
      return generation
    }
  }

  func stop(permanently: Bool = false) {
    lock.withLock {
      terminated = terminated || permanently
      acceptingFrames = false
      generation &+= 1
      latest = nil
    }
  }

  func clear() { lock.withLock { latest = nil } }

  func store(_ frame: RdpFramebuffer, generation: UInt64) {
    lock.withLock {
      guard acceptingFrames, generation == self.generation else { return }
      latest = frame
    }
  }

  func read() -> (frame: RdpFramebuffer, generation: UInt64)? {
    lock.withLock {
      guard acceptingFrames, let latest else { return nil }
      return (latest, generation)
    }
  }

  func isCurrent(_ generation: UInt64) -> Bool {
    lock.withLock { acceptingFrames && generation == self.generation }
  }
}

private final class RdpFrameUploader: @unchecked Sendable {
  private let renderer: RdpMetalRenderer
  private let lock = NSLock()
  private var active = true
  private var notificationPending = false

  init(renderer: RdpMetalRenderer) { self.renderer = renderer }

  func upload(_ frame: RdpFramebuffer, onUpdate: @escaping @Sendable (String?) -> Void) {
    let update = lock.withLock { () -> (Bool, String?) in
      guard active else { return (false, nil) }
      var failure: String?
      do {
        try renderer.uploadFrame(frame)
      } catch {
        failure = error.localizedDescription
      }
      guard !notificationPending else { return (false, nil) }
      notificationPending = true
      return (true, failure)
    }
    guard update.0 else { return }
    DispatchQueue.main.async { [weak self] in
      guard let self else { return }
      self.lock.withLock { self.notificationPending = false }
      onUpdate(update.1)
    }
  }

  func clear() {
    lock.withLock {
      active = false
      renderer.clear()
    }
  }
}

private final class WeakHostViewBox: @unchecked Sendable {
  @MainActor weak var view: RdpMetalHostingView?
}

// Preview omitted: RdpEmbeddedSessionView requires a live RDP session.
