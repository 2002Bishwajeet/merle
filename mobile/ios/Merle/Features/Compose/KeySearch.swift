import SwiftUI

/// Looks online for the key someone lacks. Nobody is asked before it is tapped.
struct KeySearch: View {
    let recipient: Recipient
    let domain: String
    let composer: Composer

    private var email: String { recipient.person.email }
    private var isSearching: Bool { composer.searched.contains(email) }

    var body: some View {
        OutlinedButton(title: "Look for \(recipient.given)'s key", icon: .search, busy: isSearching ? "Looking for \(recipient.given)'s key" : nil) {
            Task { await composer.findKey(of: recipient.person) }
        }
        if let words = composer.unfound[email] { FailureLine(words: words).padding(.top, 8) }
        Text("Merle asks \(domain), then keys.openpgp.org. Both see the address.")
            .font(.footnote)
            .foregroundStyle(Color.mute)
            .padding(.vertical, 8)
    }
}
