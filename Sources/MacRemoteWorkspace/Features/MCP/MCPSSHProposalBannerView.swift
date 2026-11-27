import AppCore
import SwiftUI

struct MCPSSHProposalBannerView: View {
  let proposal: MCPSSHProposal
  let host: HostRecord
  let approve: () async -> Void
  let reject: () async -> Void

  @State private var isResolving = false

  private var riskLabel: String {
    switch proposal.risk {
    case .readOnly: AppLocalization.string("Likely read-only")
    case .stateChanging: AppLocalization.string("May change state")
    case .destructive: AppLocalization.string("Potentially destructive")
    }
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      HStack {
        Text(AppLocalization.string("Proposed SSH command")).font(.headline)
        Spacer()
        Label(riskLabel, systemImage: proposal.risk == .readOnly ? "info.circle" : "exclamationmark.triangle")
          .font(.caption)
          .foregroundStyle(proposal.risk == .readOnly ? Color.secondary : Color.orange)
      }
      Text(AppLocalization.format("%1$@ (%2$@) — %3$@", host.displayName, host.address, host.environment.localizedTitle()))
        .font(.subheadline)
      ScrollView {
        Text(verbatim: proposal.command)
          .font(.body.monospaced())
          .textSelection(.enabled)
          .frame(maxWidth: .infinity, alignment: .leading)
      }
      .frame(maxHeight: 100)
      HStack {
        Text(AppLocalization.string("Send only at an empty shell prompt."))
          .font(.caption)
          .foregroundStyle(.secondary)
        Spacer()
        Button(AppLocalization.string("Reject")) { resolve(reject) }
        Button(AppLocalization.string("Send Once"), role: proposal.risk == .destructive ? .destructive : nil) {
          resolve(approve)
        }
      }
      .disabled(isResolving)
    }
    .padding(12)
    .background(.bar)
  }

  private func resolve(_ action: @escaping () async -> Void) {
    guard !isResolving else { return }
    isResolving = true
    Task { await action() }
  }
}
