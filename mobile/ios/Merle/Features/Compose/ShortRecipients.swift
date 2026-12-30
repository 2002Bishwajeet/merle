import SwiftUI

/// Who an answer goes to, on one line that opens into the fields.
struct ShortRecipients: View {
    let people: [Composer.Field: [Person]]
    let open: () -> Void

    var body: some View {
        Button(action: open) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Text("To").foregroundStyle(Color.mute)
                Text(names).lineLimit(1)
                Spacer(minLength: 0)
                Icon(.chevronDown, size: 18).foregroundStyle(Color.mute).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 3 }
            }
            .frame(minHeight: 52)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityHint("Shows everyone it goes to, and the subject")
    }

    private var names: String {
        [Composer.Field.to, .cc, .bcc].flatMap { people[$0] ?? [] }.map(\.name).formatted(.list(type: .and))
    }
}
