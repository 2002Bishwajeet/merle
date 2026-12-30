import SwiftUI

/// An email a search found. It opens in its conversation.
struct FoundRow: View {
    let id: UInt64
    let found: Found
    let open: (FoundEmail) -> Void

    var body: some View {
        let email = found.rows[id]
        let isHere = email.map { $0.opens != nil } ?? true
        Button { if let email { open(email) } } label: {
            ThreadRow(thread: email.map(ThreadSummary.init), isDated: true, note: isHere ? nil : String(localized: "Not on this iPhone yet"))
        }
        .buttonStyle(RowButtonStyle())
        .padding(.horizontal, 4)
        .task(id: email == nil) { await found.show(id) }
    }
}

private extension ThreadSummary {
    init(_ email: FoundEmail) {
        self.init(
            id: email.id, person: email.sender, subject: email.subject, date: email.date,
            snippet: email.snippet,
            encrypted: email.encrypted, messages: 1, unread: email.unread, starred: email.starred
        )
    }
}
