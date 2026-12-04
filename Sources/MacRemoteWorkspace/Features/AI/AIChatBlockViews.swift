import AppCore
import AppKit
import SwiftUI

private func aiScreenSummary(tables: Int, rows: Int) -> String {
  AppLocalization.format("%@ · %@",
    AppLocalization.format(tables == 1 ? "%@ table" : "%@ tables", String(tables)),
    AppLocalization.format(rows == 1 ? "%@ row" : "%@ rows", String(rows)))
}

private struct AIImageThumbnail: View {
  let image: AIImageAttachment
  var width: CGFloat = 120
  var height: CGFloat = 80

  var body: some View {
    if let decoded = NSImage(data: image.data) {
      Image(nsImage: decoded).resizable().scaledToFit()
        .frame(maxWidth: width, maxHeight: height)
        .accessibilityLabel(AppLocalization.string("Screen image"))
    }
  }
}

private struct AIScreenBadges: View {
  let cropped: Bool
  let redacted: Bool
  let masked: Bool
  let truncated: Bool

  var body: some View {
    VStack(alignment: .leading, spacing: 3) {
      if cropped { Label(AppLocalization.string("Crop"), systemImage: "crop") }
      if redacted { Label(AppLocalization.string("Secrets redacted"), systemImage: "shield") }
      if masked { Label(AppLocalization.string("Screen PII masked in text (best effort)"), systemImage: "person.crop.circle.badge.checkmark") }
      if truncated { Label(AppLocalization.string("Screen text truncated"), systemImage: "scissors") }
    }
    .font(.caption)
    .foregroundStyle(.secondary)
  }
}

struct AIChatUserBubbleView: View {
  let blocks: [AIChatContentBlock]

  var body: some View {
    HStack {
      Spacer(minLength: 24)
      VStack(alignment: .leading, spacing: 6) {
        ForEach(blocks.indices, id: \.self) { index in
          switch blocks[index] {
          case .text(let text):
            Text(AIPromptDefense.stripLeakedDelimiters(text)).font(.callout).textSelection(.enabled)
          case .attachment(.rdpScreen(_, let tables, let rows, let crop, let redacted, let masked, let truncated)):
            Label(tables > 0 ? aiScreenSummary(tables: tables, rows: rows) : AppLocalization.string("Screen context"),
                  systemImage: "display").font(.caption.bold())
            AIScreenBadges(cropped: crop != nil, redacted: redacted, masked: masked, truncated: truncated)
          case .attachment(.clipboard):
            Label(AppLocalization.string("Clipboard"), systemImage: "doc.on.clipboard").font(.caption)
          case .attachment(.terminal):
            Label(AppLocalization.string("Terminal"), systemImage: "terminal").font(.caption)
          case .attachment(.diagnostics):
            Label(AppLocalization.string("Diagnostics"), systemImage: "stethoscope").font(.caption)
          case .image(let image):
            AIImageThumbnail(image: image)
          case .toolUse, .toolResult:
            EmptyView()
          }
        }
      }
      .padding(10)
      .background(Color.accentColor.opacity(0.12), in: RoundedRectangle(cornerRadius: 10))
    }
  }
}

struct AIChatAssistantTurnView: View {
  let blocks: [AIChatContentBlock]
  var isGenerating = false
  var copied = false
  let copy: (String) -> Void
  var useAsDraft: ((String) -> Void)?

  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      if isGenerating {
        HStack { ProgressView().controlSize(.small); Text(AppLocalization.string("Generating…")).font(.caption) }
      }
      ForEach(blocks.indices, id: \.self) { index in
        switch blocks[index] {
        case .text(let text):
          message(AIPromptDefense.stripLeakedDelimiters(text))
        case .toolUse(let call):
          toolCard(name: call.name, icon: "wrench", text: call.argumentsJSON)
        case .toolResult(let result):
          toolCard(name: result.name, icon: result.isError ? "exclamationmark.triangle" : "checkmark.circle",
                   text: result.content, isError: result.isError)
        case .image(let image):
          AIImageThumbnail(image: image)
        case .attachment:
          EmptyView()
        }
      }
    }
    .padding(10).frame(maxWidth: .infinity, alignment: .leading)
    .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 12))
    .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Color.primary.opacity(0.08)))
  }

  private func toolCard(name: String, icon: String, text: String, isError: Bool = false) -> some View {
    DisclosureGroup {
      message(AIPromptDefense.stripLeakedDelimiters(text)).padding(.top, 6)
    } label: {
      Label(toolTitle(name), systemImage: icon)
        .foregroundStyle(isError ? Color.red : Color.primary)
        .accessibilityValue(isError ? AppLocalization.string("Tool failed") : "")
    }
    .font(.caption)
    .padding(7)
    .background(.quaternary, in: RoundedRectangle(cornerRadius: 6))
  }

  private func toolTitle(_ name: String) -> String {
    switch name {
    case "query_rdp_table": AppLocalization.string("Query RDP table")
    case "capture_rdp_screen": AppLocalization.string("Capture RDP screen")
    case "extract_rdp_tables": AppLocalization.string("Extract tables")
    case "get_rdp_session_info": AppLocalization.string("Session info")
    default: AppLocalization.string("Tool")
    }
  }

  private func message(_ text: String) -> some View {
    ForEach(AIAssistantMessageParser.parse(text)) { segment in
      switch segment {
      case .prose(_, let prose):
        let sections = AIChatProseSection.parse(prose)
        ForEach(sections.indices, id: \.self) { index in
          switch sections[index] {
          case .text(let value):
            Text(value).font(.callout).lineSpacing(3).textSelection(.enabled)
          case .table(let table, let markdown):
            tableView(table, markdown: markdown)
          }
        }
      case .code(_, let language, let content):
        VStack(alignment: .leading, spacing: 6) {
          HStack {
            Text(language ?? AppLocalization.string("Command")).font(.caption2).foregroundStyle(.secondary)
            Spacer()
            Button { copy(content) } label: { Image(systemName: copied ? "checkmark" : "doc.on.doc") }
              .help(AppLocalization.string("Copy")).accessibilityLabel(AppLocalization.string("Copy"))
            if let useAsDraft {
              Button(AppLocalization.string("Use as Draft"), systemImage: "text.insert") { useAsDraft(content) }
            }
          }.buttonStyle(.borderless)
          Text(content).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
        }.padding(8).frame(maxWidth: .infinity, alignment: .leading)
          .background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
      }
    }
  }

  private func tableView(_ table: RdpScreenTable, markdown: String) -> some View {
    VStack(alignment: .leading, spacing: 6) {
      HStack {
        Button(AppLocalization.string("Copy Markdown")) { copy(markdown) }
        Button(AppLocalization.string("Copy CSV")) { copy(table.toCSV()) }
      }.controlSize(.small)
      ScrollView(.horizontal) {
        let rows = [table.headers] + table.rows
        Grid(alignment: .leading, horizontalSpacing: 1, verticalSpacing: 1) {
          ForEach(rows.indices, id: \.self) { row in
            GridRow {
              ForEach(table.headers.indices, id: \.self) { column in
                Text(rows[row].indices.contains(column) ? rows[row][column] : "")
                  .font(row == 0 ? .caption.bold() : .caption)
                  .textSelection(.enabled)
                  .padding(6)
                  .frame(maxWidth: 240, alignment: .leading)
                  .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
                  .background(row == 0 ? Color(nsColor: .controlBackgroundColor) : Color(nsColor: .textBackgroundColor))
              }
            }
          }
        }.padding(1).background(.quaternary)
      }
    }
  }
}

private enum AIChatProseSection {
  case text(String)
  case table(RdpScreenTable, String)

  static func parse(_ prose: String) -> [Self] {
    let lines = prose.components(separatedBy: .newlines)
    var sections: [Self] = []
    var start = 0
    var index = 0
    while index + 1 < lines.count {
      let header = cells(lines[index])
      let delimiter = cells(lines[index + 1])
      guard !header.isEmpty, delimiter.count == header.count, delimiter.allSatisfy({
        $0.range(of: "^:?-+:?$", options: .regularExpression) != nil
      }) else { index += 1; continue }
      if start < index { sections.append(.text(lines[start..<index].joined(separator: "\n"))) }
      let tableStart = index
      index += 2
      var rows: [[String]] = []
      while index < lines.count {
        let row = cells(lines[index])
        guard !row.isEmpty else { break }
        rows.append(Array(row.prefix(header.count)))
        index += 1
      }
      sections.append(.table(.init(id: tableStart, headers: header, rows: rows),
                             lines[tableStart..<index].joined(separator: "\n")))
      start = index
    }
    if start < lines.count { sections.append(.text(lines[start...].joined(separator: "\n"))) }
    return sections
  }

  private static func cells(_ line: String) -> [String] {
    let line = line.trimmingCharacters(in: .whitespaces)
    var cells: [String] = []
    var cell = ""
    var escaped = false
    for character in line {
      if escaped {
        if character != "|" && character != "\\" { cell.append("\\") }
        cell.append(character)
        escaped = false
      } else if character == "\\" {
        escaped = true
      } else if character == "|" {
        cells.append(cell.trimmingCharacters(in: .whitespaces))
        cell = ""
      } else {
        cell.append(character)
      }
    }
    guard !cells.isEmpty else { return [] }
    if escaped { cell.append("\\") }
    if line.hasPrefix("|") { cells.removeFirst() }
    if !cell.isEmpty || !line.hasSuffix("|") { cells.append(cell.trimmingCharacters(in: .whitespaces)) }
    return cells
  }
}

struct AIRDPScreenAttachmentChipView: View {
  let screen: RDPScreenAttachment
  let refresh: () -> Void
  let remove: () -> Void
  let copy: (String) -> Void

  var body: some View {
    VStack(alignment: .leading, spacing: 6) {
      HStack(alignment: .top, spacing: 8) {
        if let image = screen.image { AIImageThumbnail(image: image, width: 48, height: 36) }
        else { Image(systemName: "display").accessibilityHidden(true) }
        VStack(alignment: .leading, spacing: 3) {
          Text(screen.tableCount > 0 ? aiScreenSummary(tables: screen.tableCount, rows: screen.totalRowCount)
               : AppLocalization.format("%@ lines", String(screen.document.lineCount))).bold()
          Text(screen.capturedAt, style: .time).foregroundStyle(.secondary)
        }
        Spacer(minLength: 4)
        Button(AppLocalization.string("Refresh"), systemImage: "arrow.clockwise", action: refresh)
          .labelStyle(.iconOnly).help(AppLocalization.string("Refresh"))
        if screen.tableCount > 0 {
          Menu(AppLocalization.string("Copy Table"), systemImage: "tablecells") {
            ForEach(screen.tables.indices, id: \.self) { index in
              let table = screen.tables[index]
              if screen.tableCount == 1 { copyActions(table) }
              else { Menu(AppLocalization.format("Table %@", String(index + 1))) { copyActions(table) } }
            }
          }.labelStyle(.iconOnly).menuStyle(.borderlessButton).fixedSize()
            .help(AppLocalization.string("Copy Table"))
        }
        Button(AppLocalization.string("Remove"), systemImage: "xmark", action: remove)
          .labelStyle(.iconOnly).help(AppLocalization.string("Remove"))
      }.buttonStyle(.borderless)
      AIScreenBadges(cropped: screen.regionOfInterest != nil, redacted: screen.hadRedactions,
                     masked: screen.hadPIIMasking, truncated: screen.wasTruncated)
    }.font(.caption).padding(8).background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
  }

  @ViewBuilder private func copyActions(_ table: RdpScreenTable) -> some View {
    Button(AppLocalization.string("Copy Markdown")) { copy(AIPromptDefense.stripLeakedDelimiters(table.toMarkdown())) }
    Button(AppLocalization.string("Copy CSV")) {
      let sanitized = RdpScreenTable(id: table.id,
        headers: table.headers.map(AIPromptDefense.stripLeakedDelimiters),
        rows: table.rows.map { $0.map(AIPromptDefense.stripLeakedDelimiters) })
      copy(sanitized.toCSV())
    }
  }
}

struct AIOnDeviceRefusalBannerView: View {
  let refusal: OnDeviceRefusalState
  let fallback: () -> Void

  var body: some View {
    VStack(alignment: .leading, spacing: 6) {
      Label(AppLocalization.string("On-device AI could not answer"), systemImage: "exclamationmark.circle")
        .fontWeight(.semibold)
      Text(refusal.reason).foregroundStyle(.secondary)
      if let profile = refusal.fallbackProfile {
        if profile.kind.isCloud { Text(AppLocalization.string("Cloud AI opens a preview before sending.")).foregroundStyle(.secondary) }
        Button(AppLocalization.format("Send with %@", profile.name), action: fallback)
      }
    }.font(.caption).padding(8).frame(maxWidth: .infinity, alignment: .leading)
      .background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
  }
}

struct AICloudPreviewCardView: View {
  var pending: PendingCloudSend? = nil
  let previewText: String
  var redactionChangedInput = false
  var maskScreenPII = false
  var productionWarning: String? = nil
  @Binding var productionApproved: Bool
  @State private var isPayloadExpanded = true
  @State private var inspectedImage: AIImageAttachment?
  let confirm: () -> Void
  let cancel: () -> Void

  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      Label(title, systemImage: pending == nil ? "doc.text.magnifyingglass" : "cloud")
        .font(.callout.bold())
      if redactionChangedInput { Text(AppLocalization.string("Sensitive data redacted")).foregroundStyle(.secondary) }
      DisclosureGroup(AppLocalization.string("Sanitized payload"), isExpanded: $isPayloadExpanded) {
        ScrollView {
          Text(pending?.previewText ?? AIPromptDefense.stripLeakedDelimiters(previewText))
            .font(.system(.caption, design: .monospaced)).textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
        }.frame(height: 110)
      }
      if let pending, !pending.images.isEmpty {
        ScrollView(.horizontal) {
          HStack(alignment: .top, spacing: 12) {
            ForEach(pending.images.indices, id: \.self) { index in
              let image = pending.images[index]
              VStack(alignment: .leading, spacing: 4) {
                Button {
                  inspectedImage = image
                } label: {
                  AIImageThumbnail(image: image)
                }
                .buttonStyle(.bordered)
                .accessibilityLabel(AppLocalization.string("Inspect outbound image"))
                .help(AppLocalization.string("Inspect outbound image"))
                Text(AppLocalization.format("%@×%@ px · %@ KB", String(image.width), String(image.height),
                  (Double(image.byteCount) / 1024).formatted(.number.precision(.fractionLength(1)))))
                Text("SHA-256 \(image.sha256Hex.prefix(12))…")
                  .font(.system(.caption2, design: .monospaced)).textSelection(.enabled)
              }
            }
          }
        }
        .popover(item: $inspectedImage) { image in
          AIImageThumbnail(image: image, width: 640, height: 420).padding(12)
        }
        if maskScreenPII {
          Label(AppLocalization.string("Text PII masking is best-effort and does not mask pixels in screenshots."),
                systemImage: "exclamationmark.triangle")
        }
      }
      if let productionWarning {
        Label(AppLocalization.string(productionWarning), systemImage: "exclamationmark.triangle")
        Toggle(AppLocalization.string("Allow cloud AI for this production payload"), isOn: $productionApproved)
      }
      HStack {
        Spacer()
        Button(AppLocalization.string("Cancel"), action: cancel)
        Button(action: confirm) {
          HStack(spacing: 5) {
            Text(AppLocalization.string(pending == nil ? "Generate" : "Confirm & Send"))
            Text("⇧⌘↵").font(.caption2).accessibilityHidden(true)
          }
        }
        .buttonStyle(WorkspacePrimaryButtonStyle())
        .keyboardShortcut(.return, modifiers: [.command, .shift])
        .disabled((productionWarning != nil && !productionApproved) || inspectedImage != nil)
      }
    }.font(.caption).padding(8).background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
  }

  private var title: String {
    guard let pending else { return AppLocalization.string("Sanitized payload ready") }
    if pending.isToolContinuation { return AppLocalization.string("Tool continuation (new screen data)") }
    if pending.isFromOnDeviceFallback { return AppLocalization.string("On-device fallback") }
    return AppLocalization.string("Initial cloud send")
  }
}

struct AISlashCommandPopoverView: View {
  let commands: [AISlashCommand]
  let insert: (AISlashCommand) -> Void

  var body: some View {
    VStack(alignment: .leading, spacing: 3) {
      ForEach(commands) { command in
        Button {
          insert(command)
        } label: {
          HStack {
            Text("/" + command.rawValue).font(.system(.caption, design: .monospaced).bold())
            Text(description(command)).font(.caption).foregroundStyle(.secondary)
            Spacer(minLength: 0)
          }.padding(.vertical, 3).contentShape(Rectangle())
        }.buttonStyle(.borderless)
      }
    }.padding(8).background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
  }

  private func description(_ command: AISlashCommand) -> String {
    switch command {
    case .screen: AppLocalization.string("Read the current screen")
    case .table: AppLocalization.string("Extract screen tables")
    case .count: AppLocalization.string("Count rows matching a term")
    case .explain: AppLocalization.string("Explain a Windows error")
    case .powershell: AppLocalization.string("Draft a PowerShell command")
    case .help: AppLocalization.string("Show available commands")
    }
  }
}
