import SwiftUI

/// A rule, with a way to take it out.
struct RuleChip: View {
    let rule: MailRule
    let remove: () -> Void
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        HStack(spacing: 6) {
            if let person = rule.person, !textSize.isAccessibilitySize { Avatar(person, size: 22) }
            Text(rule.words).font(.subheadline).lineLimit(textSize.isAccessibilitySize ? 3 : 1).padding(.vertical, 10)
            Button(action: remove) {
                Icon(.close, size: 14).foregroundStyle(Color.mute).frame(minWidth: 36, minHeight: 44).contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Remove \(rule.words)")
        }
        .padding(.leading, rule.person == nil || textSize.isAccessibilitySize ? 14 : 6)
        .background(Color.sheet, in: .rect(cornerRadius: 22).inset(by: 6))
    }
}
