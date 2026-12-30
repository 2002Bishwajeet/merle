import SwiftUI

/// Comparing someone's key with them, and what comes of it.
struct KeyReview: View {
    let key: SenderKey
    /// Whether it isn't used until it is accepted, as one found online.
    var isNew = false
    let decide: (KeyDecision) -> Void

    var body: some View {
        FactView(
            icon: Icon(.triangleAlert),
            color: .mute,
            title: String(localized: "Is this \(key.name)'s key?"),
            detail: String(localized: "Compare it with \(key.name) on the phone or in person. Never by mail.")
        )
        KeyCard(key: key, hasWaves: false).padding(.top, 24)
        MainButton("It matches, mark as checked") { decide(.checked) }.padding(.top, 16)
        if isNew {
            Button("Use without checking") { decide(.accepted) }
                .foregroundStyle(Color.cta)
                .frame(maxWidth: .infinity, minHeight: 44)
                .padding(.top, 4)
        }
        Button("Don't use this key", role: .destructive) { decide(.rejected) }
            .frame(maxWidth: .infinity, minHeight: 44)
            .padding(.top, 4)
    }
}
