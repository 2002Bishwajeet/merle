import SwiftUI

/// The files that came with an email.
struct FilesView: View {
    let message: OpenedMessage
    let reader: Reader

    var body: some View {
        VStack(spacing: 0) {
            ForEach(message.attachments, id: \.id) { file in
                FileRow(
                    file: file,
                    place: Files.Place(message: message.id, file: file.id),
                    files: reader.files,
                    get: { purpose in Task { await reader.get(file, of: message, to: purpose) } }
                )
                if file.id != message.attachments.last?.id { Rule() }
            }
        }
        .padding(.leading, 16)
        .outlined()
    }
}
