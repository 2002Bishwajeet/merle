import SwiftUI

/// One of a few choices, of which one holds.
struct RadioRow: View {
    let title: LocalizedStringKey
    var note: LocalizedStringKey?
    let isChosen: Bool
    let choose: () -> Void
    @ScaledMetric private var size = 20.0

    var body: some View {
        Button(action: choose) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Circle()
                    .strokeBorder(isChosen ? Color.cta : .mute, lineWidth: isChosen ? size * 0.3 : 2)
                    .frame(width: size, height: size)
                    .alignmentGuide(.firstTextBaseline) { $0[.bottom] - 4 }
                VStack(alignment: .leading, spacing: 0) {
                    Text(title).fontWeight(isChosen ? .medium : .regular)
                    if let note { Text(note).font(.subheadline).foregroundStyle(Color.mute) }
                }
                .multilineTextAlignment(.leading)
            }
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isChosen ? .isSelected : [])
    }
}
