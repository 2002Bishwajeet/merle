import SwiftUI

/// An open email: who it is from, how it is protected, and its text.
struct MessageView: View {
    let message: OpenedMessage
    let reader: Reader
    @State private var shown: ProtectionView.Page?
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SenderView(message: message).padding(.top, 12)
            if let protection = message.protection { TrustView(protection: protection) { shown = $0 } }
            ImagesNotice(message: message, reader: reader)
            content.padding(.top, 12)
            ForEach(Array(message.attachments.enumerated()), id: \.offset) { _, file in
                AttachmentRow(file: file).padding(.top, 16)
            }
        }
        .padding(.bottom, 20)
        .sheet(item: $shown) { ProtectionView(message: message, reader: reader, page: $0) }
    }

    @ViewBuilder private var content: some View {
        switch message.body {
        case .notDownloaded:
            Text("The text isn't on this phone yet.").foregroundStyle(Color.mute)
        case .text(let text):
            PlainText(text: text)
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
