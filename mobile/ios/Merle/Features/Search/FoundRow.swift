import SwiftUI

/// An email a search found. It opens in its conversation.
struct FoundRow: View {
    let email: FoundEmail?
    let open: (FoundEmail) -> Void

    var body: some View {
        Button { if let email { open(email) } } label: {
            ThreadRow(thread: email.map(ThreadSummary.init), isDated: true)
        }
        .buttonStyle(RowButtonStyle())
        .padding(.horizontal, 4)
    }
}

private extension ThreadSummary {
    init(_ email: FoundEmail) {
        self.init(
            id: email.id, person: email.sender, subject: email.subject, date: email.date,
            snippet: email.opens == nil ? String(localized: "Not on this iPhone yet") : email.snippet,
            encrypted: email.encrypted, messages: 1, unread: email.unread, starred: email.starred
        )
    }
}
