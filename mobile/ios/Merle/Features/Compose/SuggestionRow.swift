import SwiftUI

/// Someone the typed letters may be the start of.
struct SuggestionRow: View {
    let suggestion: Suggestion
    let typed: String
    let isFirst: Bool
    let choose: () -> Void

    var body: some View {
        Button(action: choose) {
            AdaptiveStack(alignment: .center) {
                HStack(spacing: 12) {
                    Avatar(suggestion.person)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(marked(suggestion.person.name))
                        Text(marked(suggestion.person.email)).font(.subheadline).foregroundStyle(Color.mute)
                    }
                    Spacer(minLength: 0)
                }
                if suggestion.hasKey {
                    HStack(spacing: 6) {
                        Icon(.lock, size: 16)
                        Text("Has a key").font(.subheadline)
                    }
                    .foregroundStyle(Color.ok)
                }
            }
            .padding(EdgeInsets(top: 8, leading: 8, bottom: 8, trailing: 8))
            .background(isFirst ? Color.selected : .clear, in: .rect(cornerRadius: 12))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isButton)
    }

    private func marked(_ text: String) -> AttributedString {
        var marked = AttributedString(text)
        let typed = typed.trimmingCharacters(in: .whitespaces)
        if let match = text.range(of: typed, options: [.caseInsensitive, .diacriticInsensitive]),
            let place = Range(match, in: marked)
        {
            marked[place].inlinePresentationIntent = .stronglyEmphasized
        }
        return marked
    }
}
