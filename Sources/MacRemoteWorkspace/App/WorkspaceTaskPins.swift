import AppCore
import SwiftUI

@MainActor
@Observable
final class WorkspaceTaskPins {
  static let shared = WorkspaceTaskPins()

  private(set) var pins: [WorkspaceTaskPin] = []
  var loadFailed = false

  private func repository() throws -> any WorkspaceTaskPinRepository {
    try AppServices.shared.openHostRepository()
  }

  func reload() {
    do {
      pins = try repository().listTaskPins()
      loadFailed = false
    } catch {
      loadFailed = true
    }
  }

  func create(name: String, hostID: String, directory: String?) throws {
    try repository().createTaskPin(name: name, hostID: hostID, remoteDirectory: directory)
    reload()
  }

  func rename(_ pin: WorkspaceTaskPin, name: String) throws {
    try repository().renameTaskPin(id: pin.id, name: name)
    reload()
  }

  func replaceHost(of pin: WorkspaceTaskPin, with hostID: String) throws {
    try repository().replaceTaskPinHost(id: pin.id, hostID: hostID)
    reload()
  }

  func delete(_ pin: WorkspaceTaskPin) throws {
    try repository().deleteTaskPin(id: pin.id)
    reload()
  }
}

struct TaskPinNameSheet: View {
  let title: String
  @Environment(\.dismiss) private var dismiss
  @FocusState private var nameFocused: Bool
  @State var name: String = ""
  let save: (String) throws -> Void
  @State private var error: String?

  var body: some View {
    VStack(alignment: .leading, spacing: 16) {
      Text(title).font(.headline)
      TextField(AppLocalization.string("Task name"), text: $name)
        .focused($nameFocused)
      if let error { Text(error).foregroundStyle(.red) }
      HStack {
        Spacer()
        Button(AppLocalization.string("Cancel"), role: .cancel) { dismiss() }
        Button(AppLocalization.string("Save")) {
          do {
            try save(name)
            dismiss()
          } catch {
            self.error = AppLocalization.string("The pinned task could not be saved.")
          }
        }
        .keyboardShortcut(.defaultAction)
        .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
      }
    }
    .padding(20)
    .frame(width: 380)
    .onAppear { nameFocused = true }
  }
}

struct PinCurrentTaskButton: View {
  let hostID: String
  var directory: String?
  @State private var showingName = false
  @State private var savedDirectory: String?

  var body: some View {
    Button(AppLocalization.string("Pin Task…"), systemImage: "pin") {
      savedDirectory = directory
      showingName = true
    }
      .sheet(isPresented: $showingName) {
        TaskPinNameSheet(title: AppLocalization.string("Pin Task…")) { name in
          try WorkspaceTaskPins.shared.create(name: name, hostID: hostID, directory: savedDirectory)
        }
      }
  }
}

struct TaskPinPreview: View {
  let pin: WorkspaceTaskPin
  let hosts: [HostRecord]
  let connect: (HostRecord, String?) -> Void
  let removed: () -> Void

  @State private var renaming = false
  @State private var confirmingRemoval = false
  @State private var replacementID: String?
  @State private var error = false

  private var host: HostRecord? { hosts.first { $0.id == pin.hostID } }

  var body: some View {
    Form {
      if let host {
        LabeledContent(AppLocalization.string("Host"), value: host.displayName)
        LabeledContent(AppLocalization.string("Address"), value: host.address)
      } else {
        Text(AppLocalization.string("The saved SSH host is unavailable."))
        if hosts.isEmpty {
          Text(AppLocalization.string("Add an SSH host to choose a replacement."))
            .foregroundStyle(.secondary)
        } else {
          Picker(AppLocalization.string("Replacement host"), selection: $replacementID) {
            Text(AppLocalization.string("Choose an SSH host")).tag(nil as String?)
            ForEach(hosts) { host in
              Text("\(host.displayName) (\(host.address))").tag(Optional(host.id))
            }
          }
          Button(AppLocalization.string("Save Replacement")) {
            if let replacementID {
              update {
                try WorkspaceTaskPins.shared.replaceHost(of: pin, with: replacementID)
              }
            }
          }
          .disabled(!hosts.contains { $0.id == replacementID })
        }
      }
      LabeledContent(
        AppLocalization.string("Arrangement"),
        value: AppLocalization.string(pin.remoteDirectory == nil ? "Terminal Only" : "Terminal and Files")
      )
      if let path = pin.remoteDirectory {
        LabeledContent(AppLocalization.string("Remote folder")) {
          Text(path).textSelection(.enabled)
        }
      }
      HStack {
        Button(AppLocalization.string("Connect"), systemImage: "bolt.horizontal") {
          if let host { connect(host, pin.remoteDirectory) }
        }
        .buttonStyle(.borderedProminent)
        .disabled(host == nil)
        Button(AppLocalization.string("Rename…")) { renaming = true }
        Button(AppLocalization.string("Remove Pin…"), role: .destructive) { confirmingRemoval = true }
      }
    }
    .formStyle(.grouped)
    .navigationTitle(pin.name)
    .sheet(isPresented: $renaming) {
      TaskPinNameSheet(title: AppLocalization.string("Rename Pinned Task"), name: pin.name) { name in
        try WorkspaceTaskPins.shared.rename(pin, name: name)
      }
    }
    .confirmationDialog(AppLocalization.string("Remove this pinned task?"), isPresented: $confirmingRemoval, titleVisibility: .visible) {
      Button(AppLocalization.string("Remove Pin"), role: .destructive) {
        update {
          try WorkspaceTaskPins.shared.delete(pin)
          removed()
        }
      }
    }
    .alert(AppLocalization.string("The pinned task could not be updated."), isPresented: $error) {
      Button(AppLocalization.string("OK"), role: .cancel) {}
    }
  }

  private func update(_ action: () throws -> Void) {
    do { try action() } catch { self.error = true }
  }
}
