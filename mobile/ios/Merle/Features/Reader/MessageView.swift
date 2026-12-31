import SwiftUI

/// An open email: who it is from, how it is protected, its invitation, its text and its files.
struct MessageView: View {
    let message: OpenedMessage
    let reader: Reader
    let session: Session
    let notJunk: () -> Void
    @State private var shown: ProtectionView.Page?
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            sender.padding(.top, 12)
            if message.canUnjunk { JunkNotice(notJunk: notJunk).padding(.top, 12) }
            if let protection = message.protection { TrustView(protection: protection) { shown = $0 } }
            if let invitation = message.invitation {
                InvitationView(invitation: invitation, message: message, reader: reader, session: session).padding(.top, 16)
            }
            ImagesNotice(message: message, reader: reader)
            content.padding(.top, 12)
            if !message.attachments.isEmpty { FilesView(message: message, reader: reader).padding(.top, 24) }
        }
        .padding(.bottom, 20)
        .sheet(item: $shown) { ProtectionView(message: message, reader: reader, page: $0) }
    }

    @ViewBuilder private var sender: some View {
        if reader.canFold(message.id) {
            Button { reader.fold(message.id) } label: { SenderView(message: message).contentShape(.rect) }
                .buttonStyle(.plain)
                .accessibilityHint("Folds this message")
        } else {
            SenderView(message: message)
        }
    }

    @ViewBuilder private var content: some View {
        switch message.body {
        case .notDownloaded:
            if reader.fetching.contains(message.id) {
                HStack(spacing: 12) {
                    ProgressView()
                    Text("Getting this email")
                }
                .foregroundStyle(Color.mute)
            } else {
                Text("The text isn't on this phone yet.").foregroundStyle(Color.mute)
                Button("Get it now") { Task { await reader.fetchAgain(message.id) } }.bold().frame(minHeight: 44)
            }
        case .text(let paragraphs):
            PlainText(paragraphs: paragraphs)
        case .html(let page):
            // Mail is written for white paper, so in the dark it keeps a white page of its own.
            let dark = scheme == .dark
            MailPage(page: page)
                .padding(dark ? EdgeInsets(top: 20, leading: 16, bottom: 20, trailing: 16) : EdgeInsets())
                .background(.white, in: .rect(cornerRadius: dark ? 12 : 0))
                .padding(.horizontal, dark ? -8 : 0)
        }
    }
}
