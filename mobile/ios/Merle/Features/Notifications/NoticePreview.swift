import SwiftUI

/// A made-up notification with what the chosen setting would have it say.
struct NoticePreview: View {
    let shows: NotifyShows

    private var title: String { shows == .onlyThatMailCame ? String(localized: "New mail") : "Marek Dvořák" }
    private var line: String? { shows == .senderAndSubject ? String(localized: "Minutes from Thursday") : nil }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(title).fontWeight(.semibold).frame(maxWidth: .infinity, alignment: .leading)
                Text("now").font(.footnote).foregroundStyle(Color.mute)
            }
            if let line { Text(line) }
        }
        .font(.subheadline)
        .padding(12)
        .background(Color.sheet, in: .rect(cornerRadius: 16))
        .overlay { RoundedRectangle(cornerRadius: 16).strokeBorder(Color.line) }
        .padding(EdgeInsets(top: 48, leading: 12, bottom: 16, trailing: 12))
        .background(alignment: .bottom) {
            Image(.welcome).resizable().scaledToFill().accessibilityHidden(true)
        }
        .clipShape(.rect(cornerRadius: 12))
        .accessibilityElement(children: .combine)
        .accessibilityLabel("A notification says: \([title, line].compactMap(\.self).joined(separator: ", "))")
    }
}
