import SwiftUI

/// Something that is on or off, with a word on what it does.
struct SettingToggle: View {
    var icon: ImageResource?
    let title: LocalizedStringKey
    var note: String?
    @Binding var isOn: Bool

    var body: some View {
        Toggle(isOn: $isOn) {
            HStack(spacing: 12) {
                if let icon { RowIcon(icon) }
                VStack(alignment: .leading, spacing: 0) {
                    Text(title)
                    if let note { Text(note).font(.subheadline).foregroundStyle(Color.mute) }
                }
            }
        }
        .tint(.cta)
        .padding(.vertical, 10)
        .frame(minHeight: 56)
    }
}
