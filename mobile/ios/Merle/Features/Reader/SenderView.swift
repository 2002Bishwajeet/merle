import SwiftUI

/// Who an email is from, to whom, and when.
struct SenderView: View {
    let message: OpenedMessage
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            if !textSize.isAccessibilitySize { Avatar(message.sender) }
            VStack(alignment: .leading, spacing: 0) {
                let line = textSize.isAccessibilitySize
                    ? AnyLayout(VStackLayout(alignment: .leading)) : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 8))
                line {
                    Text(message.sender.name).fontWeight(.semibold).frame(maxWidth: .infinity, alignment: .leading)
                    Text(message.date?.inReader ?? "").font(.footnote.monospacedDigit()).foregroundStyle(Color.mute)
                }
                Group {
                    if message.sender.email != message.sender.name { Text(message.sender.email) }
                    if let recipients = message.recipients { Text(recipients) }
                }
                .font(.subheadline)
                .foregroundStyle(Color.mute)
            }
        }
        .accessibilityElement(children: .combine)
    }
}
