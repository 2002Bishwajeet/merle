import SwiftUI

struct AttachmentRow: View {
    let file: AttachedFile

    var body: some View {
        HStack(spacing: 12) {
            Icon(.paperclip, size: 20).foregroundStyle(Color.mute)
            Text(file.name)
            Spacer(minLength: 0)
            Text(Int64(file.size), format: .byteCount(style: .file)).foregroundStyle(Color.mute)
        }
        .font(.subheadline)
        .padding(12)
        .background(Color.field, in: .rect(cornerRadius: 12))
        .accessibilityElement(children: .combine)
    }
}
