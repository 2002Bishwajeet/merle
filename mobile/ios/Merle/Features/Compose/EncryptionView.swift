import SwiftUI

/// The sheet behind "Not encrypted": why that is, who has a key, and looking for one that is missing.
struct EncryptionView: View {
    let composer: Composer
    /// The key being compared, on a page of its own.
    @State private var reviewed: SenderKey?

    var body: some View {
        Group {
            if let key = reviewed {
                BottomSheet(title: "Review key") {
                    KeyReview(key: key, isNew: true) { decision in
                        reviewed = nil
                        Task { await composer.decide(decision, on: key) }
                    }
                }
            } else {
                BottomSheet(title: composer.state.encrypted ? "Encrypted" : "Not encrypted") { recipients }
            }
        }
        .presentationBackground(Color.sheet)
        .onChange(of: reviewed) { AccessibilityNotification.ScreenChanged().post() }
        .task { await composer.checkKeys() }
    }

    @ViewBuilder private var recipients: some View {
        Text(composer.state.encryption).font(.subheadline).foregroundStyle(Color.mute).padding(.bottom, 8)
        ForEach(composer.recipients, id: \.person.email) { recipient in
            RecipientRow(recipient: recipient)
            switch recipient.key {
            case .missing(let domain): KeySearch(recipient: recipient, domain: domain, composer: composer)
            case .notInUse(let key): OutlinedButton(title: "Review key", icon: .keyRound) { reviewed = key }
            case .ready, .unusable: EmptyView()
            }
        }
        Toggle("Encrypt", isOn: Binding { composer.state.encrypted } set: { on in Task { await composer.encrypt(on) } })
            .disabled(!composer.state.encrypted && !composer.state.canEncrypt)
            .frame(minHeight: 56)
            .padding(.top, 8)
    }
}
