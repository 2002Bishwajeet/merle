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
        Text(why).font(.subheadline).foregroundStyle(Color.mute).padding(.bottom, 8)
        ForEach(composer.recipients, id: \.person.email) { recipient in
            RecipientRow(recipient: recipient)
            switch recipient.key {
            case .missing: KeySearch(person: recipient.person, composer: composer)
            case .notInUse(let key): OutlinedButton(title: "Review key", icon: .keyRound) { reviewed = key }
            case .ready, .unusable: EmptyView()
            }
        }
        Toggle("Encrypt", isOn: Binding { composer.state.encrypted } set: { on in Task { await composer.encrypt(on) } })
            .disabled(!composer.state.encrypted && !composer.state.canEncrypt)
            .frame(minHeight: 56)
            .padding(.top, 8)
    }

    private var why: String {
        let state = composer.state
        let lacking = composer.recipients.filter { $0.key != .ready }
        if lacking.isEmpty, !composer.recipients.isEmpty {
            if state.encrypted { return state.notes.first(where: \.stops)?.words ?? String(localized: "Only the people it goes to can read it.") }
            if !state.canEncrypt { return String(localized: "You need a key of your own before Merle can encrypt.") }
            return String(localized: "Everyone has a key, so Merle can encrypt it.")
        }
        let rule = String(localized: "Everyone needs a key before Merle can encrypt.")
        let keyless = lacking.filter { $0.key == .missing }.map(\.person.given)
        guard !keyless.isEmpty else { return rule }
        let names = keyless.formatted(.list(type: .and))
        return keyless.count == 1
            ? String(localized: "\(rule) \(names) has none that Merle knows.") : String(localized: "\(rule) \(names) have none that Merle knows.")
    }
}
