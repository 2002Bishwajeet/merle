import SwiftUI

/// An answer to an invitation, ticked once it is the one given.
struct AnswerButton: View {
    let answer: InvitationAnswer
    let isGiven: Bool
    let give: () -> Void

    var body: some View {
        // VoiceOver doesn't go by what can be touched.
        Button { if !isGiven { give() } } label: {
            HStack(spacing: 6) {
                if isGiven { Icon(.check, size: 16) }
                Text(answer.title).font(.subheadline.weight(.medium))
            }
            .frame(maxWidth: .infinity, minHeight: 44)
            .background(isGiven ? Color.active : .sheet, in: .rect(cornerRadius: 12))
            .outlined()
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .allowsHitTesting(!isGiven)
        .accessibilityAddTraits(isGiven ? .isSelected : [])
    }
}
