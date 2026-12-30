import SwiftUI

/// An email of a conversation that isn't open.
struct FoldedMessage: View {
    let message: MessageSummary
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        HStack(spacing: 12) {
            if !textSize.isAccessibilitySize { Avatar(message.sender) }
            VStack(alignment: .leading, spacing: 0) {
                let line = textSize.isAccessibilitySize
                    ? AnyLayout(VStackLayout(alignment: .leading)) : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 8))
                line {
                    Text(message.sender.name)
                        .font(.subheadline.weight(.medium))
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Text(message.date?.shortDay ?? "").font(.footnote).foregroundStyle(Color.mute)
                }
                Text(message.encrypted ? String(localized: "Encrypted message") : message.snippet)
                    .font(.subheadline)
                    .foregroundStyle(Color.mute)
            }
            .lineLimit(1)
        }
        .padding(.vertical, 8)
        .frame(minHeight: 64)
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
        .accessibilityHint("Opens this message")
    }
}
