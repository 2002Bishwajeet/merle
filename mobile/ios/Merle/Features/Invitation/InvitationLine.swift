import SwiftUI

/// Something an invitation says, beside its icon.
struct InvitationLine<Content: View>: View {
    let icon: ImageResource
    @ViewBuilder let content: Content

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Icon(icon, size: 18).foregroundStyle(Color.mute).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 4 }
            VStack(alignment: .leading, spacing: 2) { content }
        }
        .font(.subheadline)
        .accessibilityElement(children: .combine)
    }
}
