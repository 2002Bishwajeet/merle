import SwiftUI

/// Leaving the message for later, when it was last kept, and sending it.
struct ComposeToolbar: ToolbarContent {
    let saved: Date?
    let close: () -> Void
    let send: () -> Void

    var body: some ToolbarContent {
        ToolbarItem(placement: .topBarLeading) { Button(role: .close, action: close) }
        ToolbarItem(placement: .topBarLeading) {
            Text(saved.map { "Saved \($0.formatted(date: .omitted, time: .shortened))" } ?? "")
                .font(.subheadline)
                .foregroundStyle(Color.mute)
                .fixedSize()
        }
        .sharedBackgroundVisibility(.hidden)
        ToolbarItem(placement: .topBarTrailing) {
            Button(action: send) {
                HStack(spacing: 8) {
                    Icon(.send, size: 18)
                    Text("Send").bold()
                }
                .foregroundStyle(Color.ctaInk)
            }
            .buttonStyle(.glassProminent)
        }
    }
}
