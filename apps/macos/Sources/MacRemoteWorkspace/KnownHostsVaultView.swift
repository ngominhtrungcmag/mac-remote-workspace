import AppCore
import SwiftUI

public struct KnownHostsVaultView: View {
  @StateObject private var viewModel = KnownHostsViewModel()
  @State private var showingRandomartSheet = false

  public init() {}

  public var body: some View {
    VStack(spacing: 0) {
      if viewModel.isLoading && viewModel.entries.isEmpty {
        ProgressView("Reading known_hosts…")
          .frame(maxWidth: .infinity, maxHeight: .infinity)
      } else if viewModel.entries.isEmpty {
        emptyStateView
      } else {
        contentList
      }
    }
    .navigationTitle("Known Hosts")
    .toolbar {
      ToolbarItem(placement: .primaryAction) {
        Button {
          viewModel.loadEntries()
        } label: {
          Label("Refresh", systemImage: "arrow.clockwise")
        }
        .help("Reload known_hosts file")
      }
    }
    .searchable(text: $viewModel.searchQuery, prompt: "Search host, algorithm, or fingerprint")
    .onAppear {
      viewModel.loadEntries()
    }
    .sheet(item: $viewModel.showRandomartForEntry) { entry in
      RandomartSheet(entry: entry)
    }
    .confirmationDialog(
      "Remove host key?",
      isPresented: Binding(
        get: { viewModel.entryPendingDeletion != nil },
        set: { if !$0 { viewModel.entryPendingDeletion = nil } }
      ),
      titleVisibility: .visible
    ) {
      if let target = viewModel.entryPendingDeletion {
        Button("Remove Key", role: .destructive) {
          viewModel.removeEntry(target)
        }
      }
      Button("Cancel", role: .cancel) {
        viewModel.entryPendingDeletion = nil
      }
    } message: {
      if let target = viewModel.entryPendingDeletion {
        Text("Remove host key for '\(target.hostPattern)'?\n\nFuture connections will treat this host as unknown and require verifying its fingerprint. This also allows resolving host key mismatches after a server key rotation.")
      }
    }
    .alert("Known Hosts Error", isPresented: Binding(
      get: { viewModel.errorMessage != nil },
      set: { if !$0 { viewModel.errorMessage = nil } }
    )) {
      Button("OK", role: .cancel) {
        viewModel.errorMessage = nil
      }
    } message: {
      Text(viewModel.errorMessage ?? "An error occurred.")
    }
  }

  // MARK: - Subviews

  private var emptyStateView: some View {
    VStack(spacing: 12) {
      Image(systemName: "checkmark.shield")
        .font(.system(size: 40))
        .foregroundStyle(.secondary)
        .accessibilityHidden(true)

      Text("No trusted host keys yet")
        .font(.title2.weight(.semibold))
        .accessibilityAddTraits(.isHeader)

      Text("When you connect to an SSH host and verify its identity, its public key will be saved here. You can inspect fingerprints and rotate trusted keys at any time.")
        .foregroundStyle(.secondary)
        .multilineTextAlignment(.center)
        .frame(maxWidth: 440)
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
  }

  private var contentList: some View {
    List(selection: $viewModel.selectedEntry) {
      ForEach(viewModel.filteredEntries) { entry in
        KnownHostRow(
          entry: entry,
          onShowRandomart: {
            viewModel.showRandomartForEntry = entry
          },
          onRemove: {
            viewModel.confirmRemoval(for: entry)
          }
        )
        .tag(entry)
      }
    }
    .listStyle(.inset(alternatesRowBackgrounds: true))
  }
}

private struct KnownHostRow: View {
  let entry: KnownHostEntry
  let onShowRandomart: () -> Void
  let onRemove: () -> Void

  var body: some View {
    VStack(alignment: .leading, spacing: 6) {
      HStack(alignment: .center, spacing: 8) {
        Image(systemName: entry.isHashed ? "number.square" : "lock.shield")
          .foregroundStyle(.tint)
          .accessibilityHidden(true)

        Text(entry.isHashed ? "Hashed Host (OpenSSH)" : entry.hostPattern)
          .font(.headline)
          .lineLimit(1)

        if let marker = entry.marker {
          Text(marker)
            .font(.caption2.weight(.bold))
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(Color.orange.opacity(0.2))
            .foregroundStyle(.orange)
            .clipShape(Capsule())
        }

        Spacer()

        Text(algorithmBadgeText)
          .font(.caption.monospaced().weight(.medium))
          .padding(.horizontal, 6)
          .padding(.vertical, 2)
          .background(Color.secondary.opacity(0.15))
          .clipShape(RoundedRectangle(cornerRadius: 4))

        Button(action: onShowRandomart) {
          Label("Visual Art", systemImage: "sparkles")
            .labelStyle(.iconOnly)
        }
        .buttonStyle(.borderless)
        .help("View visual randomart")

        Button(role: .destructive, action: onRemove) {
          Label("Remove", systemImage: "trash")
            .labelStyle(.iconOnly)
        }
        .buttonStyle(.borderless)
        .help("Remove trusted host key")
      }

      HStack(spacing: 8) {
        Text("SHA256: " + entry.keyRecord.fingerprintSHA256.replacingOccurrences(of: "SHA256:", with: ""))
          .font(.caption.monospaced())
          .foregroundStyle(.secondary)
          .lineLimit(1)
          .textSelection(.enabled)

        Button {
          NSPasteboard.general.clearContents()
          NSPasteboard.general.setString(entry.keyRecord.fingerprintSHA256, forType: .string)
        } label: {
          Image(systemName: "doc.on.doc")
            .font(.caption)
        }
        .buttonStyle(.borderless)
        .help("Copy fingerprint")

        if let comment = entry.keyRecord.comment, !comment.isEmpty {
          Spacer()
          Text(comment)
            .font(.caption)
            .foregroundStyle(.tertiary)
            .lineLimit(1)
        }
      }
    }
    .padding(.vertical, 4)
  }

  private var algorithmBadgeText: String {
    let alg = entry.keyRecord.algorithm.uppercased()
    if let bits = entry.keyRecord.bitLength {
      return "\(alg) \(bits)"
    }
    return alg
  }
}

private struct RandomartSheet: View {
  let entry: KnownHostEntry
  @Environment(\.dismiss) private var dismiss

  var body: some View {
    VStack(alignment: .leading, spacing: 14) {
      HStack {
        VStack(alignment: .leading, spacing: 2) {
          Text("Host Key Visual Randomart")
            .font(.headline)
          Text(entry.isHashed ? "Hashed host entry" : entry.hostPattern)
            .font(.subheadline)
            .foregroundStyle(.secondary)
        }
        Spacer()
        Button("Done") {
          dismiss()
        }
        .keyboardShortcut(.cancelAction)
      }

      Divider()

      VStack(alignment: .leading, spacing: 6) {
        Text("Algorithm: \(entry.keyRecord.algorithm) (\(entry.keyRecord.bitLength.map { "\($0) bits" } ?? "unknown"))")
          .font(.caption)
        Text("Fingerprint: \(entry.keyRecord.fingerprintSHA256)")
          .font(.caption.monospaced())
          .textSelection(.enabled)
      }

      if let art = entry.keyRecord.visualArt, !art.isEmpty {
        VStack(alignment: .leading, spacing: 4) {
          Text("Visual Art (Out-of-band verification)")
            .font(.caption.weight(.semibold))
            .foregroundStyle(.secondary)

          Text(art)
            .font(.system(.caption, design: .monospaced))
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(NSColor.textBackgroundColor))
            .clipShape(RoundedRectangle(cornerRadius: 6))
            .overlay(
              RoundedRectangle(cornerRadius: 6)
                .stroke(Color.secondary.opacity(0.2), lineWidth: 1)
            )
        }
      } else {
        Text("No visual randomart available for this key format.")
          .font(.caption)
          .foregroundStyle(.secondary)
      }
    }
    .padding(20)
    .frame(width: 440)
  }
}
