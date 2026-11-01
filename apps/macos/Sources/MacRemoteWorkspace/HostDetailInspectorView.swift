import AppCore
import SwiftUI

/// Right-hand detail inspector for the selected host.
/// Shows host metadata, environment, actions (SSH, Windows App, Edit, Move, Delete).
struct HostDetailInspectorView: View {
  let host: HostRecord
  let workspaces: [WorkspaceRecord]
  let groups: [HostGroupRecord]
  let onConnectSSH: (HostRecord) -> Void
  let onLaunchRDP: (HostRecord) -> Void
  let onBrowseSFTP: (HostRecord) -> Void
  let onShowMetrics: (HostRecord) -> Void
  let onEdit: (HostRecord) -> Void
  let onMove: (HostRecord, WorkspaceRecord, String?) -> Void
  let onDelete: (HostRecord) -> Void

  private var hostWorkspace: WorkspaceRecord? {
    workspaces.first(where: { $0.id == host.workspaceID })
  }

  private var hostGroup: HostGroupRecord? {
    host.groupID.flatMap { id in groups.first(where: { $0.id == id }) }
  }

  var body: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 20) {
        // Header
        VStack(alignment: .leading, spacing: 6) {
          HStack(spacing: 8) {
            Image(systemName: "server.rack")
              .font(.title2)
              .foregroundStyle(.secondary)

            Text(host.displayName)
              .font(.title2.weight(.bold))
              .lineLimit(2)
          }

          HStack(spacing: 8) {
            Text(host.address)
              .font(.callout.monospaced())
              .foregroundStyle(.secondary)
              .textSelection(.enabled)

            environmentBadge(host.environment)
          }
        }
        .padding(.bottom, 4)

        Divider()

        // Primary Connection Actions
        VStack(spacing: 10) {
          Button {
            onConnectSSH(host)
          } label: {
            Label("Connect SSH", systemImage: "terminal")
              .frame(maxWidth: .infinity)
          }
          .buttonStyle(.borderedProminent)
          .controlSize(.large)
          .accessibilityLabel("Connect SSH to \(host.displayName)")

          Button {
            onLaunchRDP(host)
          } label: {
            Label("Open in Windows App", systemImage: "arrow.up.forward.app")
              .frame(maxWidth: .infinity)
          }
          .buttonStyle(.bordered)
          .controlSize(.regular)
          .accessibilityLabel("Open \(host.displayName) in Windows App")

          Button {
            onBrowseSFTP(host)
          } label: {
            Label("Browse Files (SFTP)", systemImage: "folder")
              .frame(maxWidth: .infinity)
          }
          .buttonStyle(.bordered)
          .controlSize(.regular)
          .accessibilityLabel("Browse SFTP files on \(host.displayName)")

          Button {
            onShowMetrics(host)
          } label: {
            Label("Host Metrics", systemImage: "gauge.with.dots.needle.33percent")
              .frame(maxWidth: .infinity)
          }
          .buttonStyle(.bordered)
          .controlSize(.regular)
          .accessibilityLabel("Show metrics for \(host.displayName)")
        }

        Divider()

        // Host Information
        VStack(alignment: .leading, spacing: 12) {
          Text("Host Details")
            .font(.headline)
            .foregroundStyle(.primary)

          Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 10) {
            GridRow {
              Text("Workspace")
                .foregroundStyle(.secondary)
              Text(hostWorkspace?.name ?? "Unknown")
                .fontWeight(.medium)
            }

            GridRow {
              Text("Group")
                .foregroundStyle(.secondary)
              Text(hostGroup?.name ?? "Ungrouped")
                .foregroundStyle(hostGroup == nil ? .secondary : .primary)
            }

            GridRow {
              Text("Environment")
                .foregroundStyle(.secondary)
              Text(host.environment.title)
                .fontWeight(.medium)
                .foregroundStyle(host.environment == .production ? .red : .primary)
            }

            GridRow {
              Text("Address")
                .foregroundStyle(.secondary)
              Text(host.address)
                .font(.body.monospaced())
                .textSelection(.enabled)
            }
          }
        }

        Divider()

        // Management Actions
        VStack(alignment: .leading, spacing: 10) {
          Text("Manage")
            .font(.headline)
            .foregroundStyle(.primary)

          HStack(spacing: 8) {
            Button {
              onEdit(host)
            } label: {
              Label("Edit…", systemImage: "pencil")
                .frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered)
            .accessibilityLabel("Edit host \(host.displayName)")

            moveMenu
              .frame(maxWidth: .infinity)
          }

          Button(role: .destructive) {
            onDelete(host)
          } label: {
            Label("Delete Host…", systemImage: "trash")
              .frame(maxWidth: .infinity)
          }
          .buttonStyle(.bordered)
          .tint(.red)
          .accessibilityLabel("Delete host \(host.displayName)")
        }

        Spacer(minLength: 20)
      }
      .padding(16)
    }
    .background(.background)
    .frame(minWidth: 260, idealWidth: 290, maxWidth: 340)
  }

  private var moveMenu: some View {
    Menu {
      ForEach(workspaces) { workspace in
        Menu(workspace.name) {
          Button("Ungrouped") {
            onMove(host, workspace, nil)
          }
          .disabled(host.workspaceID == workspace.id && host.groupID == nil)

          let workspaceGroups = groups.filter { $0.workspaceID == workspace.id }
          if !workspaceGroups.isEmpty { Divider() }
          ForEach(workspaceGroups) { group in
            Button(group.name) {
              onMove(host, workspace, group.id)
            }
            .disabled(host.workspaceID == workspace.id && host.groupID == group.id)
          }
        }
      }
    } label: {
      Label("Move…", systemImage: "folder")
        .frame(maxWidth: .infinity)
    }
    .buttonStyle(.bordered)
    .disabled(workspaces.isEmpty)
    .accessibilityLabel("Move \(host.displayName) to workspace or group")
  }

  @ViewBuilder
  private func environmentBadge(_ environment: HostEnvironment) -> some View {
    Text(environment.title)
      .font(.caption2.weight(.semibold))
      .padding(.horizontal, 6)
      .padding(.vertical, 2)
      .background(
        Capsule()
          .fill(environment == .production ? Color.red.opacity(0.18) : Color.primary.opacity(0.08))
      )
      .foregroundStyle(environment == .production ? .red : .secondary)
  }
}
