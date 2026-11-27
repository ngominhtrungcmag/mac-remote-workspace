import AppCore
import Foundation
import Observation
import SwiftUI

@MainActor
@Observable
public final class KnownHostsViewModel {
  public private(set) var rdpCertificates: [RdpCertificateRecord] = []
  public var selectedRdpCertificate: RdpCertificateRecord? = nil
  public var rdpCertificatePendingRevocation: RdpCertificateRecord? = nil
  public private(set) var entries: [KnownHostEntry] = []
  public private(set) var isLoading: Bool = false
  public var errorMessage: String? = nil
  public var searchQuery: String = ""
  public var selectedEntry: KnownHostEntry? = nil
  public var entryPendingDeletion: KnownHostEntry? = nil
  public var showRandomartForEntry: KnownHostEntry? = nil

  @ObservationIgnored private var loadTask: Task<Void, Never>?
  @ObservationIgnored private var removeTask: Task<Void, Never>?
  @ObservationIgnored private var revokeTask: Task<Void, Never>?
  private let rdpTrustService: (any RdpHostCertificateVerifier)?
  private let trustService: NativeSSHHostTrustService

  public init(trustService: NativeSSHHostTrustService, rdpTrustService: (any RdpHostCertificateVerifier)? = nil) {
    self.trustService = trustService
    self.rdpTrustService = rdpTrustService
  }

  public convenience init() {
    self.init(
      trustService: NativeSSHHostTrustService(knownHostsFileURL: NativeSSHHostTrustService.defaultKnownHostsURL, audit: NativeSSHHostTrustService.appAuditSink),
      rdpTrustService: NativeRdpCertificateTrustService(repository: QuickConnectRdpSessionResources())
    )
  }

  deinit {
    loadTask?.cancel()
    removeTask?.cancel()
    revokeTask?.cancel()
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

  public var filteredRdpCertificates: [RdpCertificateRecord] {
    let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    guard !query.isEmpty else { return rdpCertificates }
    return rdpCertificates.filter { cert in
      [cert.host, String(cert.port), "\(cert.host):\(cert.port)", cert.subjectCN, cert.issuerCN, cert.sha256Fingerprint, cert.formattedFingerprint]
        .contains { $0.lowercased().contains(query) }
    }
  }

  public func confirmRevocation(for certificate: RdpCertificateRecord) {
    rdpCertificatePendingRevocation = certificate
  }

  public func revokeRdpCertificate(_ certificate: RdpCertificateRecord) {
    guard let rdpTrustService else { return }
    revokeTask?.cancel()
    revokeTask = Task { [weak self] in
      do {
        try await rdpTrustService.revokeTrust(host: certificate.host, port: certificate.port)
        guard !Task.isCancelled, let self else { return }
        if self.selectedRdpCertificate?.id == certificate.id { self.selectedRdpCertificate = nil }
        self.rdpCertificatePendingRevocation = nil
        self.loadEntries()
      } catch {
        guard !Task.isCancelled, let self else { return }
        self.errorMessage = error.localizedDescription
        self.rdpCertificatePendingRevocation = nil
      }
    }
  }

  public func loadEntries() {
    loadTask?.cancel()
    isLoading = true
    errorMessage = nil
    loadTask = Task.detached(priority: .userInitiated) { [weak self, trustService, rdpTrustService] in
      do {
        let loaded = try trustService.loadAllKnownHosts(isCancelled: { Task.isCancelled })
        let certificates = try await rdpTrustService?.listTrustedCertificates() ?? []
        guard !Task.isCancelled else { return }
        await MainActor.run { [weak self] in
          guard !Task.isCancelled, let self else { return }
          self.entries = loaded
          self.rdpCertificates = certificates
          self.isLoading = false
        }
      } catch {
        guard !Task.isCancelled else { return }
        await MainActor.run { [weak self] in
          guard !Task.isCancelled, let self else { return }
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
    removeTask?.cancel()
    removeTask = Task.detached(priority: .userInitiated) { [weak self, trustService] in
      do {
        try trustService.removeKnownHostEntry(entry)
        guard !Task.isCancelled else { return }
        await MainActor.run { [weak self] in
          guard !Task.isCancelled, let self else { return }
          self.loadEntries()
          if self.selectedEntry?.id == entry.id {
            self.selectedEntry = nil
          }
          if self.entryPendingDeletion?.id == entry.id {
            self.entryPendingDeletion = nil
          }
        }
      } catch {
        guard !Task.isCancelled else { return }
        await MainActor.run { [weak self] in
          guard !Task.isCancelled, let self else { return }
          self.errorMessage = error.localizedDescription
          self.entryPendingDeletion = nil
        }
      }
    }
  }
}
