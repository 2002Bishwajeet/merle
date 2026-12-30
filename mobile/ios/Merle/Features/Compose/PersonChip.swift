import SwiftUI

/// Someone the message goes to, with a way to take them out.
struct PersonChip: View {
    let person: Person
    let remove: () -> Void

    var body: some View {
        HStack(spacing: 6) {
            Avatar(person, size: 24).font(.caption)
            Text(person.name).font(.subheadline).lineLimit(1)
            Button(action: remove) {
                Icon(.close, size: 14).foregroundStyle(Color.mute).frame(minWidth: 36, minHeight: 44).contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Remove \(person.name)")
        }
        .padding(.leading, 4)
        .background(Color.selected, in: .capsule.inset(by: 6))
    }
}
