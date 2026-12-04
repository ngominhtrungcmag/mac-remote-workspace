import AppCore
import SwiftUI

final class AppServices: @unchecked Sendable {
  static let shared = AppServices()

  private let lock = NSLock()
  private let repositoryProvider: @Sendable () throws -> SQLiteHostRepository
  private var repository: SQLiteHostRepository?
  private let tabLayouts: SSHSessionRestoreStore
  let hostTrustService: NativeSSHHostTrustService

  init(
    repositoryProvider: @escaping @Sendable () throws -> SQLiteHostRepository = { try SQLiteHostRepository.openApplicationRepository() },
    trustService: NativeSSHHostTrustService = NativeSSHHostTrustService(
      knownHostsFileURL: NativeSSHHostTrustService.defaultKnownHostsURL, audit: NativeSSHHostTrustService.appAuditSink),
    tabLayouts: SSHSessionRestoreStore = SSHSessionRestoreStore(url: SSHSessionRestoreStore.defaultURL)
  ) {
    self.repositoryProvider = repositoryProvider
    self.hostTrustService = trustService
    self.tabLayouts = tabLayouts
  }

  func openHostRepository() throws -> SQLiteHostRepository {
    lock.lock()
    defer { lock.unlock() }
    if let repository { return repository }
    let opened = try makeHostRepositoryConnection()
    repository = opened
    return opened
  }

  func makeHostRepositoryConnection() throws -> SQLiteHostRepository {
    try repositoryProvider()
  }

  func credentialRefListing() throws -> [CredentialRefRecord] {
    try openHostRepository().listCredentialRefs()
  }

  func makeTabRestoration() throws -> SSHSessionTabRestoration {
    SSHSessionTabRestoration(repository: try openHostRepository(),
      layouts: tabLayouts)
  }
}

private struct AppServicesKey: EnvironmentKey {
  static let defaultValue = AppServices.shared
}

extension EnvironmentValues {
  var appServices: AppServices {
    get { self[AppServicesKey.self] }
    set { self[AppServicesKey.self] = newValue }
  }
}
