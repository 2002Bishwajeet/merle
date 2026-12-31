import SwiftUI

/// Leaving the message for later, when it was last kept, and sending it, now or at a time.
struct ComposeToolbar: ToolbarContent {
    let composer: Composer
    let send: () -> Void
    let sendLater: () -> Void

    var body: some ToolbarContent {
        ToolbarItem(placement: .topBarLeading) { Button(role: .close) { Task { await composer.close() } } }
        if let saved = composer.state.saved {
            ToolbarItem(placement: .topBarLeading) {
                Text("Saved \(saved, format: .dateTime.hour().minute())")
                    .font(.subheadline)
                    .foregroundStyle(Color.mute)
                    .fixedSize()
            }
            .sharedBackgroundVisibility(.hidden)
        }
        ToolbarItem(placement: .topBarTrailing) {
            Button("Send later", image: .calendarClock, action: sendLater).disabled(composer.isSending)
        }
        ToolbarSpacer(.fixed, placement: .topBarTrailing)
        ToolbarItem(placement: .topBarTrailing) {
            Button(action: send) {
                HStack(spacing: 8) {
                    Icon(.send, size: 18)
                    Text("Send").bold()
                }
                .foregroundStyle(Color.ctaInk)
            }
            .buttonStyle(.glassProminent)
            .disabled(composer.isSending)
        }
    }
}
