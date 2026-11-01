import AppCore
import SwiftUI

public struct TransfersQueueView: View {
  @ObservedObject var queue: SFTPTransferQueue
  @State private var filter: TransferFilter = .all

  private enum TransferFilter: String, CaseIterable, Identifiable {
    case all = "All"
    case active = "Active"
    case finished = "Finished"

    var id: Self { self }
  }

  public init(queue: SFTPTransferQueue) {
    self.queue = queue
  }

  public var body: some View {
    VStack(spacing: 0) {
      if queue.items.isEmpty {
        emptyStateView
      } else {
        contentList
      }
    }
    .navigationTitle("Transfers")
    .toolbar {
      ToolbarItem(placement: .primaryAction) {
        Button("Clear Finished") {
          queue.clearFinished()
        }
        .disabled(!hasFinishedItems)
      }
    }
  }

  private var hasFinishedItems: Bool {
    queue.items.contains { item in
      switch item.status {
      case .completed, .cancelled, .failed: return true
      default: return false
      }
    }
  }

  private var filteredItems: [SFTPTransferItem] {
    switch filter {
    case .all:
      return queue.items
    case .active:
      return queue.items.filter { item in
        switch item.status {
        case .queued, .running: return true
        default: return false
        }
      }
    case .finished:
      return queue.items.filter { item in
        switch item.status {
        case .completed, .cancelled, .failed: return true
        default: return false
        }
      }
    }
  }

  private var emptyStateView: some View {
    VStack(spacing: 12) {
      Image(systemName: "arrow.left.arrow.right")
        .font(.system(size: 40))
        .foregroundStyle(.secondary)
        .accessibilityHidden(true)

      Text("No file transfers yet")
        .font(.title2.weight(.semibold))
        .accessibilityAddTraits(.isHeader)

      Text("File uploads and downloads initiated during SFTP sessions will appear here with live progress and status.")
        .foregroundStyle(.secondary)
        .multilineTextAlignment(.center)
        .frame(maxWidth: 440)
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
  }

  private var contentList: some View {
    VStack(spacing: 0) {
      HStack {
        Picker("Filter", selection: $filter) {
          ForEach(TransferFilter.allCases) { f in
            Text(f.rawValue).tag(f)
          }
        }
        .pickerStyle(.segmented)
        .frame(maxWidth: 240)

        Spacer()

        Text("\(queue.items.count) total transfers")
          .font(.caption)
          .foregroundStyle(.secondary)
      }
      .padding(.horizontal)
      .padding(.vertical, 8)

      Divider()

      if filteredItems.isEmpty {
        ContentUnavailableView(
          filter == .active ? "No active transfers" : "No finished transfers",
          systemImage: "tray",
          description: Text("Switch the filter to All to see every transfer.")
        )
        .frame(maxHeight: .infinity)
      } else {
      List(filteredItems) { item in
        TransferRow(item: item, onCancel: {
          queue.cancelTransfer(id: item.id)
        })
      }
      .listStyle(.inset(alternatesRowBackgrounds: true))
      }
    }
  }
}

private struct TransferRow: View {
  let item: SFTPTransferItem
  let onCancel: () -> Void

  var body: some View {
    VStack(alignment: .leading, spacing: 6) {
      HStack(spacing: 10) {
        Image(systemName: item.kind == .upload ? "arrow.up.circle.fill" : "arrow.down.circle.fill")
          .font(.title2)
          .foregroundStyle(item.kind == .upload ? Color.blue : Color.green)
          .accessibilityHidden(true)

        VStack(alignment: .leading, spacing: 2) {
          HStack(spacing: 6) {
            Text(item.sourceDescription)
              .font(.headline)
              .lineLimit(1)
              .truncationMode(.middle)
              .help(item.sourceDescription)

            Image(systemName: "arrow.right")
              .font(.caption2)
              .foregroundStyle(.tertiary)

            Text(item.destinationDescription)
              .font(.caption)
              .foregroundStyle(.secondary)
              .lineLimit(1)
              .truncationMode(.middle)
              .help(item.destinationDescription)
          }

          HStack(spacing: 8) {
            Text(statusDescription)
              .font(.caption.weight(.medium))
              .foregroundStyle(statusColor)
              .lineLimit(2)
              .help(statusDescription)

            if item.totalBytes > 0 {
              Text("•")
                .foregroundStyle(.tertiary)
              Text(byteCountString)
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)
            }
          }
        }

        Spacer()

        if isRunningOrQueued {
          Button("Cancel", role: .destructive, action: onCancel)
            .buttonStyle(.bordered)
            .controlSize(.small)
            .accessibilityLabel("Cancel \(item.sourceDescription)")
        }
      }

      if case .running(let progress) = item.status {
        ProgressView(value: progress)
          .progressViewStyle(.linear)
          .accessibilityLabel("Transfer progress")
          .accessibilityValue("\(Int((progress * 100).rounded())) percent")
          .padding(.top, 2)
      }
    }
    .padding(.vertical, 4)
  }

  private var isRunningOrQueued: Bool {
    switch item.status {
    case .queued, .running: return true
    default: return false
    }
  }

  private var statusDescription: String {
    item.status.label
  }

  private var statusColor: Color {
    switch item.status {
    case .completed: return .green
    case .running: return .blue
    case .queued: return .secondary
    case .failed: return .red
    case .cancelled: return .orange
    }
  }

  private var byteCountString: String {
    let formatter = ByteCountFormatter()
    formatter.countStyle = .file
    let trans = formatter.string(fromByteCount: item.transferredBytes)
    let total = formatter.string(fromByteCount: item.totalBytes)
    return "\(trans) / \(total)"
  }
}
