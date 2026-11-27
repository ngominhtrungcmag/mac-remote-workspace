import AppCore
import SwiftUI

final class AppServices: @unchecked Sendable {
  static let shared = AppServices()

  private let lock = NSLock()
  private let repositoryProvider: @Sendable () throws -> SQLiteHostRepository
  private var repository: SQLiteHostRepository?
  let hostTrustService: NativeSSHHostTrustService

  init(
    repositoryProvider: @escaping @Sendable () throws -> SQLiteHostRepository = { try SQLiteHostRepository.openApplicationRepository() },
    trustService: NativeSSHHostTrustService = NativeSSHHostTrustService(
      knownHostsFileURL: NativeSSHHostTrustService.defaultKnownHostsURL, audit: NativeSSHHostTrustService.appAuditSink)
  ) {
    self.repositoryProvider = repositoryProvider
    self.hostTrustService = trustService
  }

  func openHostRepository() throws -> SQLiteHostRepository {
    lock.lock()
    defer { lock.unlock() }
    if let repository { return repository }
    let opened = try repositoryProvider()
    repository = opened
    return opened
  }

  func credentialRefListing() throws -> [CredentialRefRecord] {
    try openHostRepository().listCredentialRefs()
  }

  func makeTabRestoration() throws -> SSHSessionTabRestoration {
    SSHSessionTabRestoration(repository: try openHostRepository(),
      layouts: SSHSessionRestoreStore(url: SSHSessionRestoreStore.defaultURL))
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
