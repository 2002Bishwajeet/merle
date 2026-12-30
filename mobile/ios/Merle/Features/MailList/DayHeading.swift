import SwiftUI

/// What the rows below it have in common, most often their day.
struct DayHeading: View {
    let title: String

    var body: some View {
        Text(title)
            .font(.footnote.weight(.medium))
            .foregroundStyle(Color.mute)
            .padding(EdgeInsets(top: 6, leading: 24, bottom: 4, trailing: 24))
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityAddTraits(.isHeader)
    }
}
