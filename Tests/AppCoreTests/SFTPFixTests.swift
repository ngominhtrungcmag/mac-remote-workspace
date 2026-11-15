import Foundation
import XCTest
@testable import AppCore

/// Regression tests for SFTP defects SSH-09, SSH-10, and SSH-12.
final class SFTPFixTests: XCTestCase {
  // MARK: - SSH-09: ls -l / ls -ln parsing with spaces in owner/group

  func testCapturedOpenSSHNumericListingPreservesNamesAndMetadata() {
    // Captured from /usr/bin/sftp ls -lna against the disposable loopback fixture.
    let lines = [
      "-rw-r--r--    ? 502      20              5 Nov 15 16:36   name  with spaces  ",
      "drwx------    ? 502      20            192 Nov 15 16:36 .",
      "drwx------    ? 502      20         111904 Nov 15 16:36 ..",
      "drwxr-xr-x    ? 502      20             64 Nov 15 16:36 directory",
      "lrwxr-xr-x    ? 502      20             11 Nov 15 16:36 link",
      "-rw-r--r--    ? 502      20              5 Nov 15 16:36 regular.txt",
    ]
    let entries = NativeSFTPClient.parseListingOutput(lines.joined(separator: "\n"), inDirectory: "/tmp")
    XCTAssertEqual(entries.count, 4)
    XCTAssertEqual(entries.first?.name, "directory")
    XCTAssertEqual(entries.first?.isDirectory, true)
    XCTAssertEqual(entries.first?.size, 64)
    let spaced = entries.first { $0.name == "  name  with spaces  " }
    XCTAssertEqual(spaced?.path, "/tmp/  name  with spaces  ")
    XCTAssertEqual(spaced?.size, 5)
    let link = entries.first { $0.name == "link" }
    XCTAssertEqual(link?.isSymlink, true)
    XCTAssertEqual(link?.size, 11)
    XCTAssertNil(link?.symlinkTarget)
    XCTAssertEqual(entries.first { $0.name == "regular.txt" }?.size, 5)
  }

  func testListingRejectsInvalidLinkCounts() {
    for links in ["-1", "+1", "unknown", "??", "1?"] {
      XCTAssertTrue(NativeSFTPClient.parseListingOutput(
        "-rw-r--r-- \(links) 502 20 5 Nov 15 16:36 file", inDirectory: "/tmp").isEmpty)
    }
  }

  func testNumericListingNeverParsesMetadataInsideFilename() {
    for date in ["1960", "2026", "19:45"] {
      let entries = NativeSFTPClient.parseListingOutput(
        "-rw-r--r-- 1 501 20 5 Jan 1 \(date) 1 Jan 1 2020 x", inDirectory: "/tmp")
      XCTAssertEqual(entries.count, 1)
      XCTAssertEqual(entries.first?.name, "1 Jan 1 2020 x")
      XCTAssertEqual(entries.first?.path, "/tmp/1 Jan 1 2020 x")
      XCTAssertEqual(entries.first?.size, 5)
    }
  }

  func testListingRejectsNonNumericOwnership() {
    for ownership in ["user 20", "501 group", "john doe domain users"] {
      XCTAssertTrue(NativeSFTPClient.parseListingOutput(
        "-rw-r--r-- 1 \(ownership) 5 Jan 1 2026 file", inDirectory: "/tmp").isEmpty)
    }
  }

  func testParseListingRejectsMalformedLinesAndControlCharacters() {
    // A line with no valid size/date tokens must fail closed (return empty from parseListingOutput).
    let invalidLine = "-rw-r--r-- 1 user group not_a_size Oct 30 19:45 file.txt"
    XCTAssertTrue(NativeSFTPClient.parseListingOutput(invalidLine, inDirectory: "/tmp").isEmpty)

    // Control characters in filename must be rejected.
    let controlCharLine = "-rw-r--r-- 1 501 20 100 Oct 30 19:45 bad\u{0007}file.txt"
    XCTAssertTrue(NativeSFTPClient.parseListingOutput(controlCharLine, inDirectory: "/tmp").isEmpty)

    // Batch command uses numeric UIDs/GIDs (-lna or -lan).
    XCTAssertTrue(
      NativeSFTPClient.listDirectoryBatchCommands(forQuotedPath: "\"/srv\"").contains {
        $0 == "ls -lna" || $0 == "ls -lan"
      }
    )
  }

  // MARK: - SSH-10: Symlink representation

  func testParseListingPreservesSymlinkMetadata() {
    let rawOutput = """
    lrwxr-xr-x   1 501  20  18 Oct 30 19:47 current -> /srv/releases/2026
    """
    let entries = NativeSFTPClient.parseListingOutput(rawOutput, inDirectory: "/var/www")
    XCTAssertEqual(entries.count, 1)
    let entry = entries[0]
    XCTAssertEqual(entry.name, "current")
    XCTAssertEqual(entry.path, "/var/www/current")
    XCTAssertFalse(entry.isDirectory)
    XCTAssertTrue(entry.isSymlink)
    XCTAssertEqual(entry.symlinkTarget, "/srv/releases/2026")
  }

  // MARK: - SSH-12: Upload progress fraction uses known local totalBytes

  @MainActor
  func testUploadProgressUsesItemTotalBytesWhenCallbackTotalIsZero() {
    let queue = SFTPTransferQueue()
    let upload = SFTPTransferItem(
      kind: .upload,
      sourceDescription: "archive.tar",
      destinationDescription: "/remote/archive.tar",
      totalBytes: 1000,
      transferredBytes: 0,
      status: .running(progress: nil)
    )
    queue.insertActiveItemForTesting(upload)

    // Initial 0 transferred bytes keeps progress indeterminate.
    queue.updateProgress(id: upload.id, transferred: 0, total: 0)
    XCTAssertEqual(queue.items.first { $0.id == upload.id }?.status, .running(progress: nil))

    // Once acknowledged bytes arrive with total=0, progress uses item.totalBytes (400 / 1000 = 0.4).
    queue.updateProgress(id: upload.id, transferred: 400, total: 0)
    XCTAssertEqual(queue.items.first { $0.id == upload.id }?.transferredBytes, 400)
    XCTAssertEqual(queue.items.first { $0.id == upload.id }?.status, .running(progress: 0.4))
  }
}
