import SwiftUI

/// Someone the message goes to, with a way to take them out.
struct PersonChip: View {
    let person: Person
    let remove: () -> Void
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        HStack(spacing: 6) {
            if !textSize.isAccessibilitySize { Avatar(person, size: 24) }
            Text(person.name).font(.subheadline).lineLimit(textSize.isAccessibilitySize ? 3 : 1).padding(.vertical, 10)
            Button(action: remove) {
                Icon(.close, size: 14).foregroundStyle(Color.mute).frame(minWidth: 36, minHeight: 44).contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Remove \(person.name)")
        }
        .padding(.leading, textSize.isAccessibilitySize ? 16 : 4)
        .background(Color.selected, in: .rect(cornerRadius: 22).inset(by: 6))
    }
}
