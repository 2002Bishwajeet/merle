import SwiftUI

/// A message that waits to be sent: it opens to be written on, and can go now, at another time or not at all.
struct ScheduledRow: View {
    let message: ThreadSummary
    let isLeaving: Bool
    let session: Session
    let open: () -> Void
    @State private var picksTime = false
    @State private var asksToDelete = false

    var body: some View {
        Button(action: open) { ThreadRow(thread: message) }
            .buttonStyle(RowButtonStyle())
            .padding(.horizontal, 4)
            .disabled(isLeaving)
            .contextMenu {
                if !isLeaving {
                    Button("Send now", image: .send, action: send)
                    Button("Change time", image: .calendarClock) { picksTime = true }
                    Button("Delete", image: .trash, role: .destructive) { asksToDelete = true }
                }
            }
            .swipeActions(edge: .trailing) {
                if !isLeaving {
                    Button("Delete", image: .trash) { asksToDelete = true }.tint(.red)
                    Button("Change time", image: .calendarClock) { picksTime = true }.tint(.swipe)
                }
            }
            .swipeActions(edge: .leading, allowsFullSwipe: false) {
                if !isLeaving { Button("Send now", image: .send, action: send).tint(.swipe) }
            }
            .sheet(isPresented: $picksTime) {
                TimeSheet.sendLater { try await session.reschedule(message.id, at: $0) }
            }
            .confirmationDialog("Delete this message?", isPresented: $asksToDelete, titleVisibility: .visible) {
                Button("Delete message", role: .destructive) { Task { await session.deleteScheduled(message.id) } }
            } message: {
                Text("It won't be sent, and it is deleted here and from the server's Drafts.")
            }
    }

    private func send() { Task { await session.sendNow(message.id) } }
}
