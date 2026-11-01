import SwiftUI
import AppKit
import UniformTypeIdentifiers
import AppCore

public enum ImportExportTab: String, CaseIterable, Identifiable {
  case export = "Export"
  case importTab = "Import"

  public var id: Self { self }
}

public struct InventoryImportExportSheet: View {
  @ObservedObject var store: WorkspaceStore
  @Environment(\.dismiss) private var dismiss

  @State private var selectedTab: ImportExportTab = .export

  // Export State
  @State private var exportFormat: ExportFormat = .json
  @State private var exportStatusMessage: String?
  @State private var exportErrorMessage: String?

  // Import State
  @State private var selectedImportURL: URL?
  @State private var importPreview: InventoryImportPreview?
  @State private var conflictPolicy: ImportConflictPolicy = .skip
  @State private var isAnalyzing = false
  @State private var importErrorMessage: String?
  @State private var importSuccessResult: ImportExecutionResult?

  public enum ExportFormat: String, CaseIterable, Identifiable {
    case json = "JSON Document (.json)"
    case csv = "Comma-Separated Values (.csv)"

    public var id: Self { self }
  }

  public init(store: WorkspaceStore, initialTab: ImportExportTab = .export) {
    self.store = store
    self._selectedTab = State(initialValue: initialTab)
  }

  public var body: some View {
    VStack(spacing: 0) {
      // Header
      HStack {
        Text("Inventory Management")
          .font(.headline)
        Spacer()
        Button("Done") {
          dismiss()
        }
        .keyboardShortcut(.cancelAction)
      }
      .padding()

      Divider()

      Picker("Action", selection: $selectedTab) {
        ForEach(ImportExportTab.allCases) { tab in
          Text(tab.rawValue).tag(tab)
        }
      }
      .pickerStyle(.segmented)
      .padding([.horizontal, .top])

      TabView(selection: $selectedTab) {
        exportPane
          .tag(ImportExportTab.export)

        importPane
          .tag(ImportExportTab.importTab)
      }
      .tabViewStyle(.automatic)
      .padding()
    }
    .frame(minWidth: 540, idealWidth: 600, minHeight: 460, idealHeight: 520)
  }

  // MARK: - Export View

  private var exportPane: some View {
    VStack(alignment: .leading, spacing: 16) {
      Text("Export Workspace & Host Inventory")
        .font(.title3.bold())

      Text("Export your workspaces, host groups, and host configurations to a portable file for backup or sharing. All credentials, passwords, private keys, passphrases, and SSH trust decisions are strictly excluded.")
        .font(.subheadline)
        .foregroundColor(.secondary)

      GroupBox {
        VStack(alignment: .leading, spacing: 8) {
          HStack {
            Label("Workspaces to export:", systemImage: "folder")
            Spacer()
            Text("\(store.workspaces.count)").bold()
          }
          HStack {
            Label("Host groups to export:", systemImage: "folder.badge.gearshape")
            Spacer()
            Text("\(store.groups.count)").bold()
          }
          HStack {
            Label("Configured hosts:", systemImage: "desktopcomputer")
            Spacer()
            Text("\(store.hosts.count)").bold()
          }
        }
        .padding(4)
      }

      VStack(alignment: .leading, spacing: 6) {
        Text("Export Format")
          .font(.subheadline.bold())
        Picker("Format", selection: $exportFormat) {
          ForEach(ExportFormat.allCases) { fmt in
            Text(fmt.rawValue).tag(fmt)
          }
        }
        .pickerStyle(.radioGroup)
      }

      if let status = exportStatusMessage {
        Label(status, systemImage: "checkmark.circle.fill")
          .foregroundColor(.green)
          .font(.subheadline)
      }

      if let err = exportErrorMessage {
        Label(err, systemImage: "exclamationmark.triangle.fill")
          .foregroundColor(.red)
          .font(.subheadline)
      }

      Spacer()

      HStack {
        Spacer()
        Button {
          performExport()
        } label: {
          Label("Export to File...", systemImage: "square.and.arrow.up")
        }
        .buttonStyle(.borderedProminent)
        .controlSize(.large)
        .disabled(store.hosts.isEmpty && store.workspaces.isEmpty)
      }
    }
  }

  // MARK: - Import View

  private var importPane: some View {
    VStack(alignment: .leading, spacing: 14) {
      Text("Import Inventory (FR-014 / TC-012)")
        .font(.title3.bold())

      Text("Import hosts and workspaces from a JSON or CSV export file. A safe dry-run preview is generated first to check for duplicate hosts before making changes.")
        .font(.subheadline)
        .foregroundColor(.secondary)

      HStack {
        Button {
          selectImportFile()
        } label: {
          Label(selectedImportURL == nil ? "Choose File (JSON or CSV)..." : "Change File...", systemImage: "doc.badge.plus")
        }

        if let url = selectedImportURL {
          Text(url.lastPathComponent)
            .font(.subheadline.bold())
            .lineLimit(1)
        }
      }

      if isAnalyzing {
        ProgressView("Analyzing import file...")
          .padding()
      } else if let preview = importPreview {
        GroupBox("Dry-Run Validation Summary") {
          VStack(alignment: .leading, spacing: 6) {
            HStack {
              Text("Hosts found in file:")
              Spacer()
              Text("\(preview.totalHostsInFile)").bold()
            }
            HStack {
              Text("Valid hosts to import:")
              Spacer()
              Text("\(preview.hosts.count)").foregroundColor(.green).bold()
            }
            HStack {
              Text("Workspaces to create:")
              Spacer()
              Text("\(preview.workspaces.count)")
            }
            if !preview.conflicts.isEmpty {
              HStack {
                Text("Conflicts with existing hosts:")
                Spacer()
                Text("\(preview.conflicts.count)")
                  .foregroundColor(.orange)
                  .bold()
              }
            }
            if !preview.validationErrors.isEmpty {
              VStack(alignment: .leading, spacing: 2) {
                Text("Validation Errors:")
                  .foregroundColor(.red)
                  .bold()
                ForEach(preview.validationErrors, id: \.self) { err in
                  Text("• \(err)").font(.caption).foregroundColor(.red)
                }
              }
            }
          }
          .padding(4)
        }

        if !preview.conflicts.isEmpty {
          VStack(alignment: .leading, spacing: 6) {
            Text("Conflict Resolution Policy")
              .font(.subheadline.bold())
            Picker("Policy", selection: $conflictPolicy) {
              ForEach(ImportConflictPolicy.allCases) { policy in
                Text(policy.rawValue).tag(policy)
              }
            }
            .pickerStyle(.radioGroup)
          }
        }
      }

      if let res = importSuccessResult {
        GroupBox {
          VStack(alignment: .leading, spacing: 4) {
            Label("Import completed successfully!", systemImage: "checkmark.circle.fill")
              .foregroundColor(.green)
              .bold()
            Text("Added: \(res.addedHostsCount), Updated: \(res.updatedHostsCount), Skipped: \(res.skippedHostsCount)")
              .font(.subheadline)
            Text("Workspaces created: \(res.createdWorkspacesCount), Groups created: \(res.createdGroupsCount)")
              .font(.caption)
              .foregroundColor(.secondary)
          }
          .padding(4)
        }
      }

      if let err = importErrorMessage {
        Label(err, systemImage: "exclamationmark.triangle.fill")
          .foregroundColor(.red)
          .font(.subheadline)
      }

      Spacer()

      HStack {
        Spacer()
        Button {
          performImport()
        } label: {
          Label("Complete Import", systemImage: "tray.and.arrow.down")
        }
        .buttonStyle(.borderedProminent)
        .controlSize(.large)
        .disabled(importPreview == nil || importPreview?.canImport == false)
      }
    }
  }

  // MARK: - Actions

  private func performExport() {
    guard let repo = store.currentRepository else { return }
    exportStatusMessage = nil
    exportErrorMessage = nil

    let savePanel = NSSavePanel()
    savePanel.canCreateDirectories = true
    savePanel.title = "Export Workspace Inventory"

    switch exportFormat {
    case .json:
      savePanel.allowedContentTypes = [UTType.json]
      savePanel.nameFieldStringValue = "mrw-inventory-\(Date().formatted(.iso8601.year().month().day())).json"
    case .csv:
      savePanel.allowedContentTypes = [UTType.commaSeparatedText]
      savePanel.nameFieldStringValue = "mrw-inventory-\(Date().formatted(.iso8601.year().month().day())).csv"
    }

    guard savePanel.runModal() == .OK, let targetURL = savePanel.url else { return }

    do {
      switch exportFormat {
      case .json:
        let data = try InventoryImportExportService.exportToJSON(repository: repo)
        try data.write(to: targetURL, options: .atomic)
      case .csv:
        let csvString = try InventoryImportExportService.exportToCSV(repository: repo)
        try csvString.write(to: targetURL, atomically: true, encoding: .utf8)
      }
      exportStatusMessage = "Successfully exported to \(targetURL.lastPathComponent)"
    } catch {
      exportErrorMessage = "Export failed: \(error.localizedDescription)"
    }
  }

  private func selectImportFile() {
    let openPanel = NSOpenPanel()
    openPanel.canChooseFiles = true
    openPanel.canChooseDirectories = false
    openPanel.allowsMultipleSelection = false
    openPanel.allowedContentTypes = [UTType.json, UTType.commaSeparatedText, UTType.text, UTType.data]
    openPanel.title = "Select Inventory File to Import"

    guard openPanel.runModal() == .OK, let fileURL = openPanel.url else { return }
    selectedImportURL = fileURL
    importSuccessResult = nil
    importErrorMessage = nil
    runDryRun(fileURL: fileURL)
  }

  private func runDryRun(fileURL: URL) {
    guard let repo = store.currentRepository else { return }
    isAnalyzing = true
    importPreview = nil
    importErrorMessage = nil

    Task {
      do {
        let preview: InventoryImportPreview
        if fileURL.lastPathComponent == "config" || fileURL.pathExtension.lowercased() == "sshconfig" {
          // Declarative OpenSSH config source (P2); parsed as text only, never executed.
          let content = try String(contentsOf: fileURL, encoding: .utf8)
          preview = try InventoryImportExportService.previewSSHConfig(text: content, repository: repo)
        } else if fileURL.pathExtension.lowercased() == "csv" {
          let content = try String(contentsOf: fileURL, encoding: .utf8)
          preview = try InventoryImportExportService.previewCSV(text: content, repository: repo)
        } else {
          let data = try Data(contentsOf: fileURL)
          preview = try InventoryImportExportService.previewJSON(data: data, repository: repo)
        }

        await MainActor.run {
          self.importPreview = preview
          self.isAnalyzing = false
        }
      } catch {
        await MainActor.run {
          self.importErrorMessage = "Dry-run failed: \(error.localizedDescription)"
          self.isAnalyzing = false
        }
      }
    }
  }

  private func performImport() {
    guard let preview = importPreview else { return }
    importErrorMessage = nil

    do {
      let result = try store.importInventory(
        workspaces: preview.workspaces,
        groups: preview.groups,
        hosts: preview.hosts,
        conflictPolicy: conflictPolicy
      )
      self.importSuccessResult = result
      self.importPreview = nil
    } catch {
      self.importErrorMessage = "Import failed: \(error.localizedDescription)"
    }
  }
}
