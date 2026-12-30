import SwiftUI

/// One email of the conversation, folded or open, or the row that stands for those between.
struct ReaderPart: View {
    let part: Reader.Part
    let reader: Reader
    let list: MailList
    let session: Session
    let notJunk: () -> Void

    var body: some View {
        switch part {
        case .folded(let message):
            Button { open(message) } label: { FoldedMessage(message: message) }.buttonStyle(.plain)
            Color.line.frame(height: 1)
        case .more(let count):
            Button(action: reader.showAll) {
                HStack(spacing: 12) {
                    Icon(.ellipsis, size: 20).frame(width: 40)
                    Text("\(count) more messages").font(.subheadline)
                    Spacer(minLength: 0)
                }
                .foregroundStyle(Color.mute)
                .frame(minHeight: 48)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            Color.line.frame(height: 1)
        case .open(let message):
            MessageView(message: message, reader: reader, session: session, notJunk: notJunk)
            if message.id != reader.newest?.id { Color.line.frame(height: 1) }
        }
    }

    private func open(_ message: MessageSummary) {
        Task {
            await reader.open(message)
            await list.refresh()
        }
    }
}
