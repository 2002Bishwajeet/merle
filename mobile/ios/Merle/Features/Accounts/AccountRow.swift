import SwiftUI

struct AccountRow<Mark: View>: View {
    let title: String
    var line: String?
    var isSelected = false
    /// Whether it leads to another page.
    var leadsOn = false
    @ViewBuilder let mark: Mark
    let choose: () -> Void
    @ScaledMetric private var markWidth = 40.0
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        Button(action: choose) {
            HStack(spacing: 12) {
                // As in the list, the largest text has all the width.
                if !textSize.isAccessibilitySize { mark.frame(minWidth: markWidth) }
                VStack(alignment: .leading, spacing: 0) {
                    Text(title).fontWeight(isSelected ? .semibold : .regular)
                    if let line { Text(line).font(.subheadline).foregroundStyle(Color.mute) }
                }
                .multilineTextAlignment(.leading)
                Spacer(minLength: 0)
                if isSelected { Icon(.check).foregroundStyle(Color.cta) }
                if leadsOn { Icon(.chevronRight, size: 18).foregroundStyle(Color.mute) }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(minHeight: 56)
        }
        .buttonStyle(RowButtonStyle(background: isSelected ? .selected : .clear))
        .padding(.horizontal, -12)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}
