import CoreTransferable
import Foundation

/// A photo or video from the library, copied to a folder of its own until it is attached.
struct PickedPhoto: Transferable {
    let file: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .image, importing: copy)
        FileRepresentation(importedContentType: .movie, importing: copy)
    }

    @Sendable private static func copy(_ received: ReceivedTransferredFile) throws -> PickedPhoto {
        let place = URL.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: place, withIntermediateDirectories: true)
        let file = place.appending(path: received.file.lastPathComponent)
        try FileManager.default.copyItem(at: received.file, to: file)
        return PickedPhoto(file: file)
    }
}
