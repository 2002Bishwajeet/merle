import SwiftUI

/// A tool in the bar under a message: an icon, tinted while what it does is on.
struct BarButton: View {
    let title: LocalizedStringKey
    let icon: ImageResource
    var isOn: Bool?
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Icon(icon)
                .foregroundStyle(isOn == true ? Color.cta : Color.ink)
                .frame(minWidth: 44, minHeight: 44)
                .background(isOn == true ? Color.selected : .clear, in: .rect(cornerRadius: 12))
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
        .accessibilityShowsLargeContentViewer { Label(title, image: icon) }
        .accessibilityAddTraits(isOn == nil ? [] : .isToggle)
        .accessibilityValue(isOn.map { $0 ? Text("On") : Text("Off") } ?? Text(verbatim: ""))
    }
}
