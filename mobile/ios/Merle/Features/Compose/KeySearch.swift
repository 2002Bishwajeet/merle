import SwiftUI

/// Looks online for the key someone lacks. Nobody is asked before it is tapped.
struct KeySearch: View {
    let person: Person
    let composer: Composer

    private var isSearching: Bool { composer.searched.contains(person.email) }

    var body: some View {
        OutlinedButton(title: "Look for \(person.given)'s key", icon: .search, busy: isSearching ? "Looking for \(person.given)'s key" : nil) {
            Task { await composer.findKey(of: person) }
        }
        if let words = composer.unfound[person.email] { FailureLine(words: words).padding(.top, 8) }
        Text("Merle asks \(person.domain), then keys.openpgp.org. Both see the address.")
            .font(.footnote)
            .foregroundStyle(Color.mute)
            .padding(.vertical, 8)
    }
}
