import AppCore
import SwiftUI

public struct HostMetricsSheet: View {
  let host: HostRecord
  @StateObject private var viewModel: HostMetricsViewModel
  @State private var confirmingRotation = false
  @Environment(\.dismiss) private var dismiss

  public init(host: HostRecord) {
    self.host = host
    _viewModel = StateObject(wrappedValue: HostMetricsViewModel(host: host))
  }

  public var body: some View {
    VStack(alignment: .leading, spacing: 14) {
      HStack {
        Label("Metrics: \(host.displayName)", systemImage: "gauge.with.dots.needle.33percent")
          .font(.headline)
        Spacer()
        Button("Close") { viewModel.stop(); dismiss() }.keyboardShortcut(.cancelAction)
      }
      Divider()

      if let challenge = viewModel.trustChallenge {
        VStack(alignment: .leading, spacing: 8) {
          Label("Unknown Host Key", systemImage: "shield.lefthalf.filled").foregroundStyle(.orange)
          Text("Host '\(challenge.host):\(challenge.port)' is not trusted yet.")
          Text("Fingerprint: \(challenge.presentedKey.fingerprintSHA256)")
            .font(.caption.monospaced()).textSelection(.enabled)
          HStack {
            Button("Trust & Refresh") { viewModel.approveTrustChallengeAndRefresh() }
              .buttonStyle(.borderedProminent)
            Button("Cancel") { viewModel.cancelTrust() }
          }
        }
      } else if let mismatch = viewModel.mismatchBlocked {
        VStack(alignment: .leading, spacing: 6) {
          Label("Host Key Mismatch - Blocked", systemImage: "exclamationmark.octagon.fill")
            .foregroundStyle(.red)
          Text("The presented key (\(mismatch.presented.fingerprintSHA256)) differs from the trusted key. No command was run.")
            .font(.caption)
          Button("Replace Trusted Key…", role: .destructive) { confirmingRotation = true }
            .confirmationDialog(
              "Replace the trusted key for this host?", isPresented: $confirmingRotation, titleVisibility: .visible
            ) {
              Button("Replace Key (verified with administrator)", role: .destructive) {
                viewModel.rotateTrustAndRefresh()
              }
            } message: {
              Text("New fingerprint: \(mismatch.presented.fingerprintSHA256). Only continue if it matches what the server administrator gave you. This is recorded in the audit log.")
            }
        }
      } else {
        connectionForm
        if let metrics = viewModel.metrics { metricsGrid(metrics) }
        if let error = viewModel.errorMessage {
          Text(error).font(.caption).foregroundStyle(.red).textSelection(.enabled)
        }
      }
      Spacer(minLength: 0)
    }
    .padding(16)
    .frame(minWidth: 460, minHeight: 380)
    .onDisappear { viewModel.stop() }
  }

  private var connectionForm: some View {
    VStack(alignment: .leading, spacing: 8) {
      HStack {
        TextField("User", text: $viewModel.username).frame(width: 160)
        TextField("Port", text: $viewModel.portString).frame(width: 70)
        Picker("Auth", selection: $viewModel.authMethod) {
          ForEach(SFTPAuthMethod.allCases) { Text($0.rawValue).tag($0) }
        }
        .frame(width: 240)
      }
      if viewModel.authMethod == .keychain {
        if viewModel.availableCredentials.isEmpty {
          Text("No credentials saved. Add one in Security → Credentials.")
            .font(.caption).foregroundStyle(.secondary)
        } else {
          Picker("Credential", selection: $viewModel.selectedCredentialID) {
            ForEach(viewModel.availableCredentials) { Text($0.label).tag(String?.some($0.id)) }
          }
        }
      }
      HStack {
        Button { viewModel.refresh() } label: {
          if viewModel.isLoading { ProgressView().controlSize(.small) } else { Text("Refresh") }
        }
        .buttonStyle(.borderedProminent)
        .disabled(viewModel.isLoading)
        Picker("Polling", selection: $viewModel.pollInterval) {
          ForEach(HostMetricsPollInterval.allCases) { Text($0.label).tag($0) }
        }
        .frame(width: 200)
        if let updated = viewModel.lastUpdated {
          Text("Updated \(updated.formatted(date: .omitted, time: .standard))")
            .font(.caption).foregroundStyle(.secondary)
        }
      }
    }
  }

  private func metricsGrid(_ m: RemoteHostMetrics) -> some View {
    Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 10) {
      row("OS", m.operatingSystem == "Darwin" ? "macOS" : m.operatingSystem)
      row("Load (1/5/15m)", String(format: "%.2f  %.2f  %.2f", m.load1, m.load5, m.load15))
      row("Memory", "\(percent(m.memoryUsedFraction)) of \(bytes(m.memoryTotalBytes))")
      row("Disk /", "\(percent(m.diskUsedFraction)) of \(bytes(m.diskTotalBytes))")
      row("Uptime", uptime(m.uptimeSeconds))
    }
    .accessibilityElement(children: .contain)
  }

  private func row(_ title: String, _ value: String) -> some View {
    GridRow {
      Text(title).foregroundStyle(.secondary)
      Text(value).monospacedDigit()
    }
  }

  private func percent(_ f: Double) -> String { String(format: "%.0f%%", f * 100) }
  private func bytes(_ n: UInt64) -> String { ByteCountFormatter.string(fromByteCount: Int64(min(n, UInt64(Int64.max))), countStyle: .binary) }
  private func uptime(_ s: UInt64) -> String { "\(s / 86400)d \(s % 86400 / 3600)h \(s % 3600 / 60)m" }
}
