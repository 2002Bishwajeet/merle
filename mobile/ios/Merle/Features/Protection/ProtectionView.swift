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
                BottomSheet(title: "Review key") { KeyReview(key: key) { decide($0, key) } }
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
                    .buttonStyle(.bordered)
                    .buttonBorderShape(.capsule)
                    .controlSize(.large)
                    .padding(.top, 16)
            }
        }
    }

    private func icon(of fact: Fact) -> Icon {
        fact.kind == .encryption && fact.tone == .good ? Icon(.lock) : fact.tone.icon
    }

    private func decide(_ decision: KeyDecision, _ key: SenderKey) {
        dismiss()
        Task { await reader.decide(decision, on: key) }
    }
}
