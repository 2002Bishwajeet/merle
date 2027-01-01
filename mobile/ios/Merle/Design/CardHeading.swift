import SwiftUI

/// What the rows below it are about.
struct CardHeading: View {
    let title: LocalizedStringKey

    init(_ title: LocalizedStringKey) { self.title = title }

    var body: some View {
        Text(title).font(.headline).padding(.top, 20).padding(.bottom, 4).accessibilityAddTraits(.isHeader)
    }
}
