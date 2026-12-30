import SwiftUI

/// The email that is answered, folded below the answer.
struct AnsweredView: View {
    let answered: Answered
    @State private var isOpen = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Button { withAnimation(reduceMotion ? nil : .snappy(duration: 0.25)) { isOpen.toggle() } } label: {
                HStack(spacing: 10) {
                    Icon(.chevronRight, size: 18).rotationEffect(.degrees(isOpen ? 90 : 0))
                    title.font(.subheadline).multilineTextAlignment(.leading)
                }
                .foregroundStyle(Color.mute)
                .frame(minHeight: 44)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityValue(isOpen ? "Open" : "Folded")
            if isOpen {
                Text(answered.quoted).font(.subheadline).foregroundStyle(Color.mute).textSelection(.enabled)
            }
        }
    }

    private var title: Text {
        let name = answered.sender.name
        guard let date = answered.date?.inSentence else { return Text("\(name) wrote") }
        return Text("\(name) wrote, \(date)")
    }
}
