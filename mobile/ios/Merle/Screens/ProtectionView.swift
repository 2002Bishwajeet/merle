import SwiftUI

/// The bottom sheet behind the trust line: what protects this email, and the key its sender signs with.
struct ProtectionView: View {
    enum Page: Identifiable {
        case protection, key
        var id: Self { self }
    }

    let message: OpenedMessage
    let reader: Reader
    @State var page: Page
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        if let protection = message.protection {
            switch (page, protection.key) {
            case (.key, let key?):
                BottomSheet(title: "Review key") { review(key) }
            default:
                BottomSheet(title: "How this email is protected") { facts(protection) }
            }
        }
    }

    @ViewBuilder private func facts(_ protection: Protection) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            ForEach(Array(protection.facts.enumerated()), id: \.offset) { _, fact in
                FactView(icon: icon(of: fact), color: fact.tone.color, title: fact.title, detail: fact.detail)
            }
        }
        if let key = protection.key {
            KeyCard(key: key, hasWaves: key.state == .checked).padding(.top, 24)
            if key.state != .checked {
                Button("Review key") { page = .key }
                    .fontWeight(.semibold)
                    .buttonStyle(OutlineButtonStyle())
                    .padding(.top, 16)
            }
        }
    }

    private func icon(of fact: Fact) -> Icon {
        fact.kind == .encryption && fact.tone == .good ? Icon("lock") : fact.tone.icon
    }

    @ViewBuilder private func review(_ key: SenderKey) -> some View {
        FactView(
            icon: Icon("triangle-alert"),
            color: .mute,
            title: String(localized: "Is this \(key.name)'s key?"),
            detail: String(localized: "Compare it with \(key.name) on the phone or in person. Never by mail.")
        )
        KeyCard(key: key, hasWaves: false).padding(.top, 24)
        Button("It matches, mark as checked") { decide(.checked, key) }
            .buttonStyle(MainButtonStyle())
            .padding(.top, 16)
        Button { decide(.rejected, key) } label: {
            Text("Don't use this key").fontWeight(.medium).frame(maxWidth: .infinity, minHeight: 44).contentShape(.rect)
        }
        .buttonStyle(.plain)
        .padding(.top, 4)
    }

    private func decide(_ decision: KeyDecision, _ key: SenderKey) {
        dismiss()
        Task { await reader.decide(decision, on: key) }
    }
}

private struct FactView: View {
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
        case .checked: (Icon("circle-check", size: 16), "Key checked", .ok)
        case .notChecked: (Icon("triangle-alert", size: 16), "Not checked", .mute)
        case .rejected: (Icon("shield-alert", size: 16), "Not used", .failed)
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
