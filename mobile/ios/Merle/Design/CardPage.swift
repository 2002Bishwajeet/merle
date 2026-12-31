import SwiftUI

/// A page of Settings: its title and what it has, on a white sheet.
struct CardPage<Content: View>: View {
    let title: String
    var line: String?
    @ViewBuilder let content: Content

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text(title).font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
                if let line { Text(line).font(.subheadline).foregroundStyle(Color.mute).padding(.top, 8) }
                content
            }
            .padding(EdgeInsets(top: 24, leading: 20, bottom: 16, trailing: 20))
            .frame(maxWidth: .infinity, alignment: .leading)
            .onCard()
        }
        .cardPage(title)
    }
}

extension View {
    /// A white sheet, with the frame at its sides.
    func onCard() -> some View {
        background(Color.sheet)
            .clipShape(.rect(cornerRadius: 16))
            .overlay { RoundedRectangle(cornerRadius: 16).strokeBorder(Color.line).allowsHitTesting(false) }
            .padding(.horizontal, 8)
            .padding(.bottom, 8)
    }

    /// What the page has says its title, which the way back shows from the next one.
    func cardPage(_ title: String) -> some View {
        scrollDismissesKeyboard(.interactively)
            .foregroundStyle(Color.ink)
            .background(Color.frame)
            .navigationTitle(title)
            .toolbarTitleDisplayMode(.inline)
            .toolbar(removing: .title)
    }
}
