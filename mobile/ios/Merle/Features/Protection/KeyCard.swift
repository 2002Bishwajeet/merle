import SwiftUI

/// A key to read out loud: whose it is, whether it was checked, and its fingerprint.
struct KeyCard: View {
    let key: SenderKey
    let hasWaves: Bool
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            let line = textSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4)) : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 8))
            line {
                Text(key.name).fontWeight(.semibold).frame(maxWidth: .infinity, alignment: .leading)
                HStack(spacing: 6) {
                    state.icon
                    Text(state.word)
                }
                .font(.subheadline)
                .foregroundStyle(state.color)
            }
            Text(under).font(.subheadline).foregroundStyle(Color.mute)
            Text(rows)
                .font(.callout.monospaced())
                .lineSpacing(5)
                .padding(.top, 12)
                .textSelection(.enabled)
                .accessibilityLabel(key.groups.map { $0.map(String.init).joined(separator: " ") }.joined(separator: ", "))
        }
        .padding(EdgeInsets(top: 16, leading: 20, bottom: hasWaves ? 68 : 20, trailing: 20))
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(alignment: .bottom) { if hasWaves { Waves().padding(.bottom, 8) } }
        .background(Color.selected)
        .clipShape(.rect(cornerRadius: 16))
    }

    private var state: (icon: Icon, word: LocalizedStringKey, color: Color) {
        switch key.state {
        case .checked: (Icon(.circleCheck, size: 16), "Key checked", .ok)
        case .notChecked: (Icon(.triangleAlert, size: 16), "Not checked", .mute)
        case .rejected: (Icon(.shieldAlert, size: 16), "Not used", .failed)
        }
    }

    private var under: String {
        guard key.state == .checked, let date = key.checkedAt else { return key.email }
        return String(localized: "Checked on \(date.longDay).")
    }

    /// Five groups to a line, or two of them in the largest text.
    private var rows: String {
        let width = textSize.isAccessibilitySize ? 2 : 5
        return stride(from: 0, to: key.groups.count, by: width)
            .map { key.groups[$0..<min($0 + width, key.groups.count)].joined(separator: " ") }
            .joined(separator: "\n")
    }
}
