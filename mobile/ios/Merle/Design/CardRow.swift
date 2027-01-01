import SwiftUI

/// A row of a page of Settings, with what it is set to, and at its end a mark for what a tap does.
struct CardRow<Value: View>: View {
    var icon: ImageResource?
    let title: LocalizedStringKey
    var note: LocalizedStringKey?
    var mark: ImageResource?
    @ViewBuilder var value: Value

    var body: some View {
        HStack(spacing: 12) {
            if let icon { RowIcon(icon) }
            AdaptiveStack(alignment: .center) {
                VStack(alignment: .leading, spacing: 0) {
                    Text(title)
                    if let note { Text(note).font(.subheadline).foregroundStyle(Color.mute) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                value.font(.subheadline).foregroundStyle(Color.mute)
            }
            if let mark { Icon(mark, size: 18).foregroundStyle(Color.mute) }
        }
        .multilineTextAlignment(.leading)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, minHeight: 56, alignment: .leading)
        .contentShape(.rect)
    }
}

extension CardRow where Value == Text? {
    /// One that opens another page, unless its mark says otherwise.
    init(icon: ImageResource? = nil, title: LocalizedStringKey, note: LocalizedStringKey? = nil, value: String? = nil, mark: ImageResource = .chevronRight) {
        self.init(icon: icon, title: title, note: note, mark: mark) { value.map { Text($0) } }
    }
}
