import AppCore
import SwiftUI

@MainActor
final class SerialConsoleViewModel: ObservableObject {
  @Published private(set) var ports: [String] = []
  @Published private(set) var output = ""
  @Published private(set) var isOpen = false
  @Published private(set) var errorMessage: String?
  @Published var config = SerialConfig(path: "")
  @Published var input = ""

  private var session: SerialSession?
  private let buffer = SSHOutputBuffer(capacity: 64 * 1024)
  private static let maxOutputChars = 64 * 1024

  func refresh() {
    ports = SerialPortEnumerator.availablePorts()
    if config.path.isEmpty || !ports.contains(config.path) { config.path = ports.first ?? "" }
  }

  func open() {
    close()
    errorMessage = nil
    let buffer = buffer
    buffer.reset()
    do {
      session = try SerialSession.open(
        config,
        onData: { [weak self] data in
          buffer.append(data)
          Task { @MainActor in self?.drain() }
        },
        onClose: { [weak self] in
          Task { @MainActor in
            self?.errorMessage = "Port disconnected."
            self?.close()
          }
        })
      isOpen = true
    } catch {
      errorMessage = error.localizedDescription
    }
  }

  func close() {
    session?.close()
    session = nil
    isOpen = false
  }

  func send() {
    guard let session, !input.isEmpty else { return }
    do {
      try session.write(Data((input + "\r").utf8))
      input = ""
    } catch {
      errorMessage = error.localizedDescription
    }
  }

  private func drain() {
    output += buffer.drainDecodableString()
    if output.count > Self.maxOutputChars { output = String(output.suffix(Self.maxOutputChars)) }
  }
}

struct SerialConsoleSheet: View {
  @Environment(\.dismiss) private var dismiss
  @StateObject private var model = SerialConsoleViewModel()

  var body: some View {
    VStack(alignment: .leading, spacing: 10) {
      Text("Serial Console").font(.headline)
      HStack {
        Picker("Port", selection: $model.config.path) {
          if model.ports.isEmpty { Text("No /dev/cu.* ports").tag("") }
          ForEach(model.ports, id: \.self) { Text($0).tag($0) }
        }
        Button("Refresh") { model.refresh() }.disabled(model.isOpen)
      }
      HStack {
        Picker("Baud", selection: $model.config.baudRate) {
          ForEach(SerialConfig.standardBaudRates, id: \.self) { Text(String($0)).tag($0) }
        }
        Picker("Data", selection: $model.config.dataBits) {
          ForEach(5...8, id: \.self) { Text(String($0)).tag($0) }
        }.frame(width: 100)
        Picker("Parity", selection: $model.config.parity) {
          ForEach(SerialParity.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }.frame(width: 140)
        Picker("Stop", selection: $model.config.stopBits) {
          ForEach(1...2, id: \.self) { Text(String($0)).tag($0) }
        }.frame(width: 100)
        Picker("Flow", selection: $model.config.flowControl) {
          ForEach(SerialFlowControl.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }.frame(width: 160)
      }
      .disabled(model.isOpen)

      if let error = model.errorMessage {
        Text(error).font(.caption).foregroundStyle(.red)
      }

      ScrollView {
        Text(model.output.isEmpty ? "No output yet." : model.output)
          .font(.system(.body, design: .monospaced))
          .textSelection(.enabled)
          .frame(maxWidth: .infinity, alignment: .topLeading)
          .padding(8)
      }
      .background(Color(nsColor: .textBackgroundColor))
      .frame(minHeight: 220)

      HStack {
        TextField("Send (CR appended)…", text: $model.input)
          .font(.system(.body, design: .monospaced))
          .disabled(!model.isOpen)
          .onSubmit { model.send() }
          .accessibilityLabel("Serial input")
        Button("Send") { model.send() }.disabled(!model.isOpen || model.input.isEmpty)
      }
      HStack {
        if model.isOpen {
          Button("Disconnect") { model.close() }
        } else {
          Button("Connect") { model.open() }.disabled(model.config.path.isEmpty)
        }
        Spacer()
        Button("Close") { model.close(); dismiss() }.keyboardShortcut(.cancelAction)
      }
    }
    .padding()
    .frame(width: 720, height: 520)
    .onAppear { model.refresh() }
    .onDisappear { model.close() }
  }
}
