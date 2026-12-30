import SwiftUI

struct FactView: View {
    let icon: Icon
    let color: Color
    let title: String
    let detail: String

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            icon.foregroundStyle(color)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).fontWeight(.semibold)
                Text(detail).font(.subheadline).foregroundStyle(Color.mute)
            }
        }
        .accessibilityElement(children: .combine)
    }
}
