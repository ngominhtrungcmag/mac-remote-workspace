import AppKit
import AppCore
import SwiftUI

struct AIAssistantPanelView: View {
  @FocusState private var isComposerFocused: Bool
  @State private var model = AIAssistantViewModel()
  @State private var generationTask: Task<Void, Never>?
  @State private var insertionError: String?
  @State private var copied = false
  @State private var draftExpanded = false
  @State private var ocrTask: Task<Void, Never>?
  @State private var ocrMessage: String?
  @State private var needsCapturePermission = false
  var mode: AIAssistantSessionMode = .ssh
  let targetName: String
  let sessionID: String?
  var host: HostRecord? = nil
  var terminalContextProvider: (() -> String)? = nil
  var diagnosticContext: String? = nil
  var rdpSessionModel: RdpEmbeddedSessionModel? = nil
  var onCaptureRDPScreen: AIAssistantViewModel.RDPCaptureProvider? = nil
  @Binding var selectedCropRegion: CGRect?
  @Binding var isSelectingRegion: Bool
  var onCaptureRDPScreenOCR: (() async throws -> RdpFrameOCRResult)? = nil
  var onCancelRDPScreenOCR: (() -> Void)? = nil
  var onClose: (() -> Void)? = nil
  var send: (String) -> Void = { _ in }

  init(mode: AIAssistantSessionMode = .ssh, targetName: String, sessionID: String?,
       host: HostRecord? = nil, terminalContextProvider: (() -> String)? = nil,
       diagnosticContext: String? = nil, rdpSessionModel: RdpEmbeddedSessionModel? = nil,
       onCaptureRDPScreen: AIAssistantViewModel.RDPCaptureProvider? = nil,
       selectedCropRegion: Binding<CGRect?> = .constant(nil), isSelectingRegion: Binding<Bool> = .constant(false),
       onCaptureRDPScreenOCR: (() async throws -> RdpFrameOCRResult)? = nil,
       onCancelRDPScreenOCR: (() -> Void)? = nil, onClose: (() -> Void)? = nil,
       send: @escaping (String) -> Void = { _ in }) {
    self.mode = mode
    self.targetName = targetName
    self.sessionID = sessionID
    self.host = host
    self.terminalContextProvider = terminalContextProvider
    self.diagnosticContext = diagnosticContext
    self.rdpSessionModel = rdpSessionModel
    self.onCaptureRDPScreen = onCaptureRDPScreen
    self._selectedCropRegion = selectedCropRegion
    self._isSelectingRegion = isSelectingRegion
    self.onCaptureRDPScreenOCR = onCaptureRDPScreenOCR
    self.onCancelRDPScreenOCR = onCancelRDPScreenOCR
    self.onClose = onClose
    self.send = send
  }

  private var captureProvider: AIAssistantViewModel.RDPCaptureProvider? {
    if let onCaptureRDPScreen { return onCaptureRDPScreen }
    guard let rdpSessionModel else { return nil }
    return { region, image, pii in
      try await rdpSessionModel.captureScreenForAI(region: region, includeImage: image, redactPII: pii)
    }
  }

  private var canCapture: Bool {
    if let rdpSessionModel { return rdpSessionModel.state == .connected && rdpSessionModel.hasReceivedFrame }
    return captureProvider != nil || onCaptureRDPScreenOCR != nil
  }

  private var confirmed: Bool { model.confirmedSessionID != nil && model.confirmedSessionID == sessionID }

  var body: some View {
    VStack(spacing: 0) {
      header
      Divider()
      ScrollViewReader { proxy in
        ScrollView {
          VStack(alignment: .leading, spacing: 12) {
            if model.turns.isEmpty && model.draft.isEmpty && !model.isGenerating {
              welcome
            }
            ForEach(model.turns) { turn in
              AIChatUserBubbleView(blocks: turn.userBlocks)
              responseCard(turn.assistantBlocks)
            }
            if mode == .rdp {
              if model.isGenerating || !model.liveAssistantBlocks.isEmpty {
                responseCard(model.liveAssistantBlocks, isGenerating: model.isGenerating)
              }
            } else if model.isGenerating || (!model.draft.isEmpty && model.turns.last?.response != model.draft) {
              responseCard([.text(model.draft)], isGenerating: model.isGenerating)
            }
            if mode == .ssh && !model.draft.isEmpty && !model.isGenerating {
              insertionCard
            }
            Color.clear.frame(height: 1).id("bottom")
          }.padding(14).frame(maxWidth: .infinity, alignment: .leading)
        }
        .onChange(of: model.draft) { _, _ in proxy.scrollTo("bottom", anchor: .bottom) }
        .onChange(of: model.liveAssistantBlocks) { _, _ in proxy.scrollTo("bottom", anchor: .bottom) }
        .onChange(of: model.turns.count) { _, _ in proxy.scrollTo("bottom", anchor: .bottom) }
      }.frame(maxWidth: .infinity, maxHeight: .infinity)
      Divider()
      composer
    }
    .background(Color(nsColor: .windowBackgroundColor))
    .onAppear { Task { @MainActor in isComposerFocused = true } }
    .task {
      model.host = host
      model.sessionID = sessionID
      model.sessionMode = mode
      if let rdpSessionModel {
        model.bindRDPSession(rdpSessionModel)
        model.selectedCropRegion = selectedCropRegion
      }
      model.loadSettings()
      if let diagnosticContext { model.attachDiagnosticContext(diagnosticContext) }
    }
    .onChange(of: selectedCropRegion) { _, region in
      cancelCapture()
      model.selectedCropRegion = region
    }
    .onChange(of: rdpSessionModel?.captureSessionResetToken) { _, _ in
      cancelCapture()
      needsCapturePermission = false
    }
    .onChange(of: isSelectingRegion) { _, selecting in
      if !selecting { isComposerFocused = true }
    }
    .alert(AppLocalization.string("Allow AI access to this host?"), isPresented: Binding(
      get: { model.showHostAccessPrompt || needsCapturePermission }, set: { _ in }
    )) {
      Button(AppLocalization.string("Allow")) {
        if needsCapturePermission {
          needsCapturePermission = false
          captureScreen()
        } else {
          generationTask = Task { await model.confirmHostAccess() }
        }
      }
      Button(AppLocalization.string("Don’t Allow"), role: .cancel) {
        needsCapturePermission = false
        model.denyHostAccess()
      }
    } message: {
      Text(AppLocalization.string("The AI assistant can read the current remote desktop screen and attached context for this host."))
    }
    .onChange(of: diagnosticContext) { _, value in if let value { model.attachDiagnosticContext(value) } }
    .onChange(of: mode) { _, value in model.sessionMode = value }
    .onChange(of: sessionID) { _, value in model.sessionID = value; model.host = host }
    .onChange(of: host) { _, value in model.host = value }
    .onChange(of: model.includeImageForVision) { _, _ in cancelCapture() }
    .onChange(of: model.redactScreenPII) { _, _ in cancelCapture() }
    .onChange(of: model.selectedProfileID) { _, _ in cancelCapture() }
    .onChange(of: model.draft) { _, value in
      copied = false
      draftExpanded = AIAssistantMessageParser.firstCommandCandidate(in: value) != nil || (!value.contains("\n") && !value.isEmpty)
    }
    .task(id: copied) {
      guard copied else { return }
      try? await Task.sleep(for: .seconds(2))
      if !Task.isCancelled { copied = false }
    }
    .onDisappear { generationTask?.cancel(); ocrTask?.cancel(); onCancelRDPScreenOCR?(); model.clearConversation() }
  }

  private var header: some View {
    VStack(alignment: .leading, spacing: 7) {
      HStack {
        Image(systemName: "sparkles").foregroundStyle(Color.accentColor)
        Text(AppLocalization.string("AI assistant")).font(.headline)
        Spacer()
        Menu {
          ForEach(model.savedProfiles, id: \.id) { profile in
            Button { model.selectActiveProfile(id: profile.id) } label: {
              if profile.id == model.selectedProfileID { Label(profile.name, systemImage: "checkmark") }
              else { Text(profile.name) }
            }
          }
        } label: {
          Text(AppLocalization.string(model.providerName)).font(.caption).lineLimit(1)
        }.menuStyle(.borderlessButton).disabled(model.savedProfiles.isEmpty)
        Button { cancelCapture(); model.clearConversation(); insertionError = nil } label: { Image(systemName: "trash") }
          .disabled(model.turns.isEmpty && model.draft.isEmpty && model.prompt.isEmpty && model.attachedScreen == nil && ocrTask == nil && ocrMessage == nil)
          .help(AppLocalization.string("Clear"))
          .accessibilityLabel(AppLocalization.string("Clear"))
        if let onClose {
          Button(action: onClose) { Image(systemName: "xmark") }
            .help(AppLocalization.string("Close")).accessibilityLabel(AppLocalization.string("Close"))
        }
      }.buttonStyle(.borderless)
      HStack {
        Label(targetName, systemImage: mode == .ssh ? "terminal" : "display").font(.caption).foregroundStyle(.secondary)
        if model.environmentPolicy.isProduction {
          Text(AppLocalization.string("PRODUCTION")).font(.caption2.bold()).foregroundStyle(.orange)
            .padding(.horizontal, 6).padding(.vertical, 2).background(Color.orange.opacity(0.12), in: Capsule())
        }
        Spacer()
        if mode == .rdp {
          Menu {
            hostPolicyChoices
          } label: {
            Label(hostPolicyTitle(model.hostAccessPolicy()), systemImage: "shield").labelStyle(.iconOnly)
          }
          .menuStyle(.borderlessButton).fixedSize()
          .help(AppLocalization.string("Host access policy"))
          .accessibilityLabel(AppLocalization.string("Host access policy"))
          .accessibilityValue(hostPolicyTitle(model.hostAccessPolicy()))
        }
        Text(AppLocalization.string("Memory only")).font(.caption2).foregroundStyle(.secondary)
      }
    }.padding(.horizontal, 14).padding(.vertical, 10)
  }

  private var welcome: some View {
    VStack(spacing: 12) {
      Image(systemName: "sparkles").font(.title2).foregroundStyle(Color.accentColor)
        .padding(14).background(Color.accentColor.opacity(0.1), in: Circle())
      Text(AppLocalization.string(mode == .ssh ? "Ask about this SSH session." : "Ask about the screen, for example “How many rows match this department?”"))
        .font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center)
      ForEach(AIQuickAction.actions(for: mode), id: \.self) { action in
        Button(action.title) { apply(action) }.buttonStyle(.bordered).controlSize(.small)
      }
    }.frame(maxWidth: .infinity).padding(.vertical, 28)
  }

  private func responseCard(_ blocks: [AIChatContentBlock], isGenerating: Bool = false) -> some View {
    AIChatAssistantTurnView(blocks: blocks, isGenerating: isGenerating, copied: copied,
      copy: copy, useAsDraft: mode == .ssh ? { model.draft = $0 } : nil)
  }

  private var insertionCard: some View {
    DisclosureGroup(AppLocalization.string("Command Draft & Insert"), isExpanded: $draftExpanded) {
      VStack(alignment: .leading, spacing: 8) {
        TextEditor(text: $model.draft).font(.system(.body, design: .monospaced)).frame(height: 80)
          .accessibilityLabel(AppLocalization.string("Editable command draft"))
        let assessment = model.riskAssessment
        Label(AppLocalization.string(assessment.level == .readOnly ? "Read-only" : assessment.level == .stateChanging ? "State-changing" : "Destructive"), systemImage: "shield")
          .foregroundStyle(assessment.level == .readOnly ? Color.green : assessment.level == .stateChanging ? Color.orange : Color.red).font(.caption.bold())
        ForEach(assessment.reasons, id: \.self) { reason in Text(AppLocalization.string(reason)).font(.caption) }
        if model.requiresElevatedRiskConfirmation {
          Toggle(AppLocalization.string("I acknowledge the elevated command risk"), isOn: $model.riskAcknowledged)
        }
        Button(AppLocalization.string(copied ? "Copied" : "Copy Draft"), systemImage: "doc.on.doc") { copy(model.draft) }
        // shortcut: prompt state is user-attested until SSH exposes foreground-program detection.
        Toggle(AppLocalization.string("I confirm terminal is at shell prompt"), isOn: Binding(get: { confirmed }, set: { value in
          if value { model.confirmInsertion(sessionID: sessionID) } else { model.invalidateConfirmation() }
        })).disabled(sessionID == nil)
        Button(AppLocalization.string("Insert without Enter")) {
          do {
            try model.insert(targetSessionID: sessionID, currentSessionID: sessionID, isAtShellPrompt: confirmed, confirmed: confirmed, send: send)
            insertionError = nil
          } catch AITerminalInsertionGate.Rejection.riskAcknowledgementRequired {
            insertionError = AppLocalization.string("Acknowledge the elevated command risk before inserting.")
          } catch {
            insertionError = AppLocalization.string("Insertion rejected. Confirm the target shell prompt and use a single command without control characters.")
          }
        }.buttonStyle(WorkspacePrimaryButtonStyle()).disabled(!confirmed || sessionID == nil || model.draft.isEmpty || (model.requiresElevatedRiskConfirmation && !model.riskAcknowledged))
      }.padding(.top, 8)
    }.padding(10).background(.quaternary, in: RoundedRectangle(cornerRadius: 10))
  }

  private var composer: some View {
    VStack(alignment: .leading, spacing: 8) {
      if let ocrMessage {
        HStack {
          if ocrTask != nil { ProgressView().controlSize(.small) }
          Text(ocrMessage).font(.caption).foregroundStyle(.secondary)
        }
      }
      if let refusal = model.onDeviceRefusal {
        AIOnDeviceRefusalBannerView(refusal: refusal) {
          generationTask = Task { await model.fallbackFromOnDeviceToConfiguredProvider() }
        }
      } else if let error = insertionError ?? model.errorMessage {
        Text(error).font(.caption).foregroundStyle(.red).padding(8)
          .background(Color.red.opacity(0.1), in: RoundedRectangle(cornerRadius: 8))
      }
      if !model.isGenerating, let pending = model.pendingCloudSend {
        previewCard(pending: pending)
      } else if mode == .ssh && !model.redactionPreview.isEmpty && !model.isGenerating {
        previewCard()
      }
      if let screen = model.attachedScreen, model.pendingCloudSend == nil {
        AIRDPScreenAttachmentChipView(screen: screen, refresh: requestCapture,
          remove: { cancelCapture(); model.detachRDPScreen() }, copy: copy)
          .disabled(model.isGenerating || ocrTask != nil)
      }
      if mode == .rdp, !model.isGenerating, model.pendingCloudSend == nil,
         model.prompt.hasPrefix("/"), !model.prompt.contains(where: \.isWhitespace) {
        let commands = AISlashCommand.match(prefix: model.prompt)
        if !commands.isEmpty {
          AISlashCommandPopoverView(commands: commands) { command in
            model.prompt = "/" + command.rawValue + " "
            isComposerFocused = true
          }
        }
      }
      VStack(spacing: 4) {
        ZStack(alignment: .topLeading) {
          if model.prompt.isEmpty {
            Text(AppLocalization.string(mode == .ssh ? "Ask about this SSH session…" : "Ask about the screen or type / for commands…"))
              .foregroundStyle(.secondary).padding(.horizontal, 5).padding(.vertical, 8).allowsHitTesting(false)
          }
          TextEditor(text: $model.prompt).focused($isComposerFocused).font(.callout).scrollContentBackground(.hidden)
            .frame(height: 64).accessibilityLabel(AppLocalization.string("Prompt or selected error"))
        }
        HStack {
          if mode == .ssh, let terminalContextProvider {
            Button(AppLocalization.string("Terminal"), systemImage: "terminal") {
              model.attachTerminalContext(terminalContextProvider())
            }.help(AppLocalization.string("Attach Terminal Context"))
          } else if mode == .rdp {
            rdpToolbar
          }
          Menu {
            ForEach(AIQuickAction.actions(for: mode), id: \.self) { action in
              Button(action.title) { apply(action) }
            }
          } label: {
            Label(AppLocalization.string("Quick Actions"), systemImage: "wand.and.stars").labelStyle(.iconOnly)
          }
          .menuStyle(.borderlessButton).fixedSize()
          .help(AppLocalization.string("Quick Actions"))
          .accessibilityLabel(AppLocalization.string("Quick Actions"))
          Spacer(minLength: 4)
          if model.isGenerating {
            Button(AppLocalization.string("Stop"), systemImage: "stop.fill") { model.cancelGeneration() }
          } else if mode == .rdp, model.pendingCloudSend == nil {
            Button { submitRDP() } label: {
              composerActionLabel(model.isCloudProvider ? "Preview" : "Send")
            }
              .buttonStyle(WorkspacePrimaryButtonStyle())
              .keyboardShortcut(.return, modifiers: .command)
              .disabled(model.prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || ocrTask != nil || isSelectingRegion)
          } else if mode == .ssh && model.redactionPreview.isEmpty {
            Button { model.preparePreview() } label: {
              composerActionLabel("Preview")
            }
              .buttonStyle(WorkspacePrimaryButtonStyle())
              .keyboardShortcut(.return, modifiers: .command)
              .disabled(model.prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
          }
        }.controlSize(.small)
      }.padding(8).background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Color.primary.opacity(0.12)))
      if mode == .rdp {
        HStack(alignment: .top) {
          Label(AppLocalization.string("RDP assistant is copy-only and never sends keyboard or mouse input automatically."),
                systemImage: "lock.shield").foregroundStyle(.secondary)
          if !model.draft.isEmpty && !model.isGenerating {
            Button(AppLocalization.string("Copy Draft"), systemImage: "doc.on.doc") {
              copy(AIPromptDefense.stripLeakedDelimiters(model.draft))
            }.labelStyle(.iconOnly).help(AppLocalization.string("Copy Draft"))
          }
        }.font(.caption).buttonStyle(.borderless)
      }
    }.padding(12)
  }

  private func composerActionLabel(_ title: String) -> some View {
    HStack(spacing: 5) {
      Text(AppLocalization.string(title))
      Text("⌘↵").font(.caption2).accessibilityHidden(true)
    }
  }

  private func previewCard(pending: PendingCloudSend? = nil) -> some View {
    AICloudPreviewCardView(pending: pending, previewText: model.redactionPreview,
      redactionChangedInput: model.redactionChangedInput, maskScreenPII: model.redactScreenPII,
      productionWarning: model.isCloudProvider && model.environmentPolicy.isProduction
        ? model.environmentPolicy.securityWarning : nil,
      productionApproved: $model.allowCloudOnProduction,
      confirm: {
        generationTask = Task {
          if pending != nil { await model.confirmAndSendCloudRequest() }
          else { await model.generateDraft() }
        }
      }, cancel: {
        if mode == .rdp { model.cancelGeneration() }
        else {
          // Reassigning the prompt invalidates its legacy preview.
          let prompt = model.prompt
          model.prompt = ""
          model.prompt = prompt
        }
      })
  }

  private var rdpToolbar: some View {
    Group {
      Button(AppLocalization.string("Capture Screen"), systemImage: "camera.viewfinder", action: requestCapture)
        .labelStyle(.iconOnly).help(AppLocalization.string("Capture Screen"))
        .disabled(!canCapture || ocrTask != nil || model.isGenerating || isSelectingRegion || model.hostAccessPolicy() == .never)
      Button {
        isSelectingRegion.toggle()
      } label: {
        Label(AppLocalization.string("Select Region"), systemImage: "crop").labelStyle(.iconOnly)
          .foregroundStyle(isSelectingRegion || selectedCropRegion != nil ? Color.accentColor : Color.primary)
      }
      .help(AppLocalization.string("Select Region"))
      .accessibilityValue(isSelectingRegion ? AppLocalization.string("Selecting region") :
        selectedCropRegion != nil ? AppLocalization.string("Crop") : "")
      .disabled((!canCapture || rdpSessionModel == nil || ocrTask != nil || model.isGenerating ||
                 model.hostAccessPolicy() == .never) && !isSelectingRegion)
      Button(AppLocalization.string("Clipboard"), systemImage: "doc.on.clipboard") {
        if let text = NSPasteboard.general.string(forType: .string), !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
          model.attachClipboardContext(text)
          ocrMessage = AppLocalization.string("Clipboard text attached.")
        } else {
          ocrMessage = AppLocalization.string("No clipboard text found.")
        }
      }.labelStyle(.iconOnly).help(AppLocalization.string("Paste Error from Clipboard"))
        .disabled(ocrTask != nil || model.isGenerating || model.hostAccessPolicy() == .never)
      Menu {
        Toggle(AppLocalization.string("Auto-capture screen on send"), isOn: $model.autoCaptureScreenOnSend)
          .disabled(model.isCloudProvider)
        Text(AppLocalization.string("Cloud AI opens a preview before sending."))
        Toggle(AppLocalization.string("Include screenshot image (Vision)"), isOn: $model.includeImageForVision)
          .disabled(!model.canAttachVisionImage)
        if !model.canAttachVisionImage { Text(AppLocalization.string("This model accepts text only.")) }
        Toggle(AppLocalization.string("Mask screen PII (best-effort text only)"), isOn: $model.redactScreenPII)
        Text(AppLocalization.string("Text PII masking is best-effort and does not mask pixels in screenshots."))
        if selectedCropRegion != nil {
          Button(AppLocalization.string("Clear Crop")) { selectedCropRegion = nil }
        }
        Menu(AppLocalization.string("Host access policy")) { hostPolicyChoices }
      } label: {
        Label(AppLocalization.string("Options"), systemImage: "slider.horizontal.3").labelStyle(.iconOnly)
      }.menuStyle(.borderlessButton).fixedSize().help(AppLocalization.string("Options"))
    }.buttonStyle(.borderless)
  }

  private var hostPolicyChoices: some View {
    ForEach(AIHostAccessPolicy.allCases, id: \.self) { policy in
      Button {
        cancelCapture()
        isSelectingRegion = false
        if policy == .never { selectedCropRegion = nil }
        model.setHostAccessPolicy(policy)
      } label: {
        if policy == model.hostAccessPolicy() { Label(hostPolicyTitle(policy), systemImage: "checkmark") }
        else { Text(hostPolicyTitle(policy)) }
      }
    }
  }

  private func hostPolicyTitle(_ policy: AIHostAccessPolicy) -> String {
    switch policy {
    case .askEachTime: AppLocalization.string("Ask each time")
    case .alwaysAllow: AppLocalization.string("Always allow")
    case .never: AppLocalization.string("Never")
    }
  }

  private func submitRDP() {
    ocrMessage = nil
    generationTask = Task {
      await model.sendRDPMessage(captureProvider: canCapture ? captureProvider : nil,
        resolutionDescription: rdpSessionModel?.currentResolutionDescription,
        connectionStateLabel: rdpSessionModel?.connectionStateLabel ?? AppLocalization.string("Disconnected"))
    }
  }

  private func requestCapture() {
    guard canCapture, ocrTask == nil else { return }
    switch model.hostAccessPolicy() {
    case .alwaysAllow: captureScreen()
    case .askEachTime: needsCapturePermission = true
    case .never: break
    }
  }

  private func captureScreen() {
    guard canCapture, ocrTask == nil, model.hostAccessPolicy() != .never else { return }
    let provider = captureProvider
    let crop = model.selectedCropRegion
    let vision = model.includeImageForVision && model.canAttachVisionImage
    let pii = model.redactScreenPII
    ocrMessage = AppLocalization.string("Capturing screen text…")
    ocrTask = Task {
      defer { if !Task.isCancelled { ocrTask = nil } }
      do {
        if let provider {
          let capture = try await provider(crop, vision, pii)
          guard !Task.isCancelled else { return }
          if capture.document.plainText.isEmpty && capture.document.tables.isEmpty && capture.image == nil {
            ocrMessage = AppLocalization.string("No screen text found.")
            return
          }
          model.attachRDPScreen(capture)
        } else if let onCaptureRDPScreenOCR {
          let result = try await onCaptureRDPScreenOCR()
          guard !Task.isCancelled else { return }
          if result.redactedText.isEmpty {
            ocrMessage = AppLocalization.string("No screen text found.")
            return
          }
          model.attachRDPScreenOCRText(result.redactedText, hadRedactions: result.hadRedactions, wasTruncated: result.wasTruncated)
        }
        ocrMessage = nil
      } catch {
        guard !Task.isCancelled else { return }
        ocrMessage = AppLocalization.string(error as? RdpFrameOCRError == .noFrameAvailable
          ? "No screen frame available." : "Could not capture screen text.")
      }
    }
  }

  private func cancelCapture() {
    ocrTask?.cancel()
    if ocrTask != nil { onCancelRDPScreenOCR?() }
    ocrTask = nil
    ocrMessage = nil
  }

  private func apply(_ action: AIQuickAction) {
    model.applyQuickAction(action, terminalOutput: mode == .ssh ? terminalContextProvider?() : nil)
    isComposerFocused = true
  }

  private func copy(_ text: String) {
    NSPasteboard.general.clearContents()
    copied = NSPasteboard.general.setString(text, forType: .string)
  }
}

struct AISidebarResizeDivider: View {
  @Binding var width: CGFloat
  @State private var startWidth: CGFloat?
  var body: some View {
    Rectangle().fill(Color.primary.opacity(0.12)).frame(width: 4).contentShape(Rectangle())
      .onHover { hovering in if hovering { NSCursor.resizeLeftRight.push() } else { NSCursor.pop() } }
      .gesture(DragGesture().onChanged { value in
        if startWidth == nil { startWidth = width }
        width = min(520, max(320, (startWidth ?? width) - value.translation.width))
      }.onEnded { _ in startWidth = nil })
      .accessibilityLabel(AppLocalization.string("Resize AI sidebar"))
  }
}
