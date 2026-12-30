import SwiftUI

/// A file that goes with the message.
struct DraftFileRow: View {
    let file: DraftFile
    let remove: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            Icon(.fileText, size: 22).foregroundStyle(Color.mute)
            VStack(alignment: .leading, spacing: 2) {
                Text(file.name).font(.subheadline.weight(.medium)).lineLimit(2).truncationMode(.middle)
                Text(detail).font(.footnote).foregroundStyle(Color.mute)
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: 0)
            Button(action: remove) {
                Icon(.close, size: 18).foregroundStyle(Color.mute).frame(minWidth: 44, minHeight: 44).contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Remove \(file.name)")
        }
        .padding(EdgeInsets(top: 8, leading: 14, bottom: 8, trailing: 4))
        .background(Color.field, in: .rect(cornerRadius: 12))
    }

    private var detail: String {
        let size = Int64(clamping: file.size).formatted(.byteCount(style: .file))
        let kind = (file.name as NSString).pathExtension.uppercased()
        return kind.isEmpty ? size : "\(kind), \(size)"
    }
}
