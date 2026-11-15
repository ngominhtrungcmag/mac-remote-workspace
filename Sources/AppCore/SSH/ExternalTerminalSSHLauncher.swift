import Foundation

public enum ExternalTerminalSSHLauncherError: Error, Equatable, AppCoreLocalizedError {
  case invalidKeyFile
  case scriptWriteFailed
  case launchFailed

  public func displayDescription(locale: Locale?) -> String? {
    let message: String
    switch self {
    case .invalidKeyFile: message = "SSH identity must be an existing regular file."
    case .scriptWriteFailed: message = "Could not create the external terminal script."
    case .launchFailed: message = "Could not open the external terminal."
    }
    return AppCoreLocalization.string(message, locale: locale)
  }
}

public enum ExternalTerminalSSHLauncher {
  public static func arguments(
    host: String, settings: SSHConnectionSettings, defaultUsername: String, configurationFileURL: URL
  ) throws -> [String] {
    let savedUsername = settings.username.trimmingCharacters(in: .whitespacesAndNewlines)
    let username = savedUsername.isEmpty ? defaultUsername : savedUsername
    // Reuse native endpoint validation without requiring an existing trust store or authentication material.
    let placeholder = URL(fileURLWithPath: "/dev/null")
    try NativeSSHSession.validate(configuration: NativeSSHConfiguration(
      host: host, port: settings.port, username: username,
      knownHostsFileURL: placeholder, authentication: .identityFile(placeholder)))

    var arguments = ["-F", configurationFileURL.path, "-p", String(settings.port)]
    let keyPath = settings.keyFilePath.trimmingCharacters(in: .whitespacesAndNewlines)
    if !keyPath.isEmpty {
      let expandedPath = (keyPath as NSString).expandingTildeInPath
      let attributes = try? FileManager.default.attributesOfItem(atPath: expandedPath)
      guard attributes?[.type] as? FileAttributeType == .typeRegular else {
        throw ExternalTerminalSSHLauncherError.invalidKeyFile
      }
      arguments += ["-i", expandedPath]
    }
    if let jump = settings.proxyJump, !jump.isEmpty {
      try SSHConnectionSettings.validateProxyJump(jump)
      arguments += ["-J", jump]
    }
    return arguments + ["--", "\(username)@\(host)"]
  }

  private static func quote(_ value: String) -> String {
    "'" + value.replacingOccurrences(of: "'", with: "'\\''") + "'"
  }

  public static func script(arguments: [String], privateDirectory: URL) -> String {
    "#!/bin/sh\ntrap " + quote("rm -rf -- " + quote(privateDirectory.path))
      + " EXIT HUP INT TERM\n/usr/bin/ssh " + arguments.map(quote).joined(separator: " ")
      + "\nstatus=$?\nexit \"$status\"\n"
  }

  public static func prepareLaunch(
    host: String, settings: SSHConnectionSettings, defaultUsername: String,
    knownHostsFileURL: URL, directory: URL = FileManager.default.temporaryDirectory
  ) throws -> URL {
    let path = knownHostsFileURL.path
    // Reject SSH config escapes and token expansion so the trust-store path stays literal.
    guard knownHostsFileURL.isFileURL,
      !path.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }),
      !path.contains("\""), !path.contains("\\"), !path.contains("%"), !path.contains("${")
    else { throw ExternalTerminalSSHLauncherError.scriptWriteFailed }
    let privateDirectory = directory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    let configurationURL = privateDirectory.appendingPathComponent("ssh_config")
    let arguments = try arguments(
      host: host, settings: settings, defaultUsername: defaultUsername,
      configurationFileURL: configurationURL)
    do {
      try FileManager.default.createDirectory(
        at: privateDirectory, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
    } catch {
      throw ExternalTerminalSSHLauncherError.scriptWriteFailed
    }
    do {
      let configuration = """
        Host *
          StrictHostKeyChecking yes
          CheckHostIP no
          UserKnownHostsFile "\(path)"
          GlobalKnownHostsFile /dev/null
          UpdateHostKeys no
          ControlMaster no
          ControlPath none
          ProxyCommand none
          PermitLocalCommand no

        """
      try Data(configuration.utf8).write(to: configurationURL, options: .atomic)
      try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: configurationURL.path)
      let url = privateDirectory.appendingPathComponent("connect.command")
      try Data(script(arguments: arguments, privateDirectory: privateDirectory).utf8).write(to: url, options: .atomic)
      try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path)
      return url
    } catch {
      try? FileManager.default.removeItem(at: privateDirectory)
      throw ExternalTerminalSSHLauncherError.scriptWriteFailed
    }
  }
}
