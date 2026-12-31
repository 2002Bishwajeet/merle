import SwiftUI

extension AttachedFile {
    /// "PDF, 84 KB", and "PDF, 84 KB, on the server" for one that isn't on this phone.
    var detail: String {
        let size = Int64(clamping: size).formatted(.byteCount(style: .file))
        return here ? String(localized: "\(kindName), \(size)") : String(localized: "\(kindName), \(size), on the server")
    }

    var icon: ImageResource {
        switch kind {
        case .image: .image
        case .archive: .fileArchive
        case .document: .fileText
        case .other: .paperclip
        }
    }

    private var kindName: String {
        if kind == .image { return String(localized: "Picture") }
        let ending = URL(filePath: name).pathExtension.uppercased()
        return ending.isEmpty ? String(localized: "File") : ending
    }
}
