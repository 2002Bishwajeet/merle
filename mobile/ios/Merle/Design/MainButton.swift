import SwiftUI

/// The action a screen is for, in the accent and as wide as the screen lets it. A screen has one at most.
struct MainButton: View {
    let title: LocalizedStringKey
    /// What it is doing, while that takes time.
    var busy: LocalizedStringKey?
    let action: () -> Void

    init(_ title: LocalizedStringKey, busy: LocalizedStringKey? = nil, action: @escaping () -> Void) {
        self.title = title
        self.busy = busy
        self.action = action
    }

    var body: some View {
        // VoiceOver doesn't go by what can be touched.
        Button { if busy == nil { action() } } label: {
            HStack(spacing: 8) {
                if busy != nil { ProgressView().tint(Color.ctaInk) }
                Text(busy ?? title).bold().foregroundStyle(Color.ctaInk)
            }
            .frame(maxWidth: .infinity)
        }
        .buttonStyle(.borderedProminent)
        .buttonBorderShape(.capsule)
        .controlSize(.large)
        .allowsHitTesting(busy == nil)
    }
}
