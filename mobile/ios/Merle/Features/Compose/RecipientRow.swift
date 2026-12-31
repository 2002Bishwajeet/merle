import SwiftUI

/// Someone the message goes to, and whether it can be encrypted to them.
struct RecipientRow: View {
    let recipient: Recipient

    var body: some View {
        AdaptiveStack(alignment: .center) {
            HStack(spacing: 12) {
                Avatar(recipient.person, size: 36)
                Text(recipient.person.name)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 6) {
                Icon(recipient.key == .ready ? .circleCheck : .keyRound, size: 16)
                Text(words)
            }
            .font(.subheadline)
            .foregroundStyle(recipient.key == .ready ? Color.ok : Color.mute)
        }
        .padding(.vertical, 8)
        .frame(minHeight: 56)
        .accessibilityElement(children: .combine)
    }

    private var words: String {
        switch recipient.key {
        case .ready: String(localized: "Has a key")
        case .notInUse: String(localized: "Key not in use")
        case .unusable(let why): String(localized: "The key \(why)")
        case .missing: String(localized: "No key")
        }
    }
}
