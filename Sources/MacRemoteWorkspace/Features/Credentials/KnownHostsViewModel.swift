import AppCore
import Foundation
import Observation
import SwiftUI

@MainActor
@Observable
public final class KnownHostsViewModel {
  public private(set) var entries: [KnownHostEntry] = []
  public private(set) var isLoading: Bool = false
  public var errorMessage: String? = nil
  public var searchQuery: String = ""
  public var selectedEntry: KnownHostEntry? = nil
  public var entryPendingDeletion: KnownHostEntry? = nil
  public var showRandomartForEntry: KnownHostEntry? = nil

  private let trustService: NativeSSHHostTrustService

  public init(
    trustService: NativeSSHHostTrustService = NativeSSHHostTrustService(
      knownHostsFileURL: NativeSSHHostTrustService.defaultKnownHostsURL,
      audit: NativeSSHHostTrustService.appAuditSink
    )
  ) {
    self.trustService = trustService
  }

  public var filteredEntries: [KnownHostEntry] {
    let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    guard !query.isEmpty else { return entries }
    return entries.filter { entry in
      entry.hostPattern.lowercased().contains(query)
        || entry.keyRecord.algorithm.lowercased().contains(query)
        || entry.keyRecord.fingerprintSHA256.lowercased().contains(query)
        || (entry.keyRecord.comment?.lowercased().contains(query) ?? false)
    }
  }

  public func loadEntries() {
    isLoading = true
    errorMessage = nil
    Task.detached(priority: .userInitiated) { [trustService] in
      do {
        let loaded = try trustService.loadAllKnownHosts()
        await MainActor.run {
          self.entries = loaded
          self.isLoading = false
        }
      } catch {
        await MainActor.run {
          self.errorMessage = error.localizedDescription
          self.isLoading = false
        }
      }
    }
  }

  public func confirmRemoval(for entry: KnownHostEntry) {
    entryPendingDeletion = entry
  }

  public func removeEntry(_ entry: KnownHostEntry) {
    Task.detached(priority: .userInitiated) { [trustService] in
      do {
        try trustService.removeKnownHostEntry(entry)
        await MainActor.run {
          self.loadEntries()
          if self.selectedEntry?.id == entry.id {
            self.selectedEntry = nil
          }
          if self.entryPendingDeletion?.id == entry.id {
            self.entryPendingDeletion = nil
          }
        }
      } catch {
        await MainActor.run {
          self.errorMessage = error.localizedDescription
          self.entryPendingDeletion = nil
        }
      }
    }
  }
}
