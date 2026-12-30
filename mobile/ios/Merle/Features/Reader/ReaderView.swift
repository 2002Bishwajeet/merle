import SwiftUI

/// A conversation: its letters on one white sheet, which runs under the system's glass bars.
struct ReaderView: View {
    @State var reader: Reader
    let list: MailList
    let answer: (UInt64, AnswerKind) -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let failure = reader.failure {
                    Text(failure).font(.subheadline).foregroundStyle(Color.failed).padding(.bottom, 12)
                }
                if let conversation = reader.conversation {
                    Text(conversation.subject ?? String(localized: "No subject"))
                        .font(.title2.weight(.semibold))
                        .textSelection(.enabled)
                        .accessibilityAddTraits(.isHeader)
                        .padding(.bottom, 8)
                    ForEach(reader.parts) { ReaderPart(part: $0, reader: reader, list: list) }
                }
            }
            .padding(EdgeInsets(top: 20, leading: 16, bottom: 12, trailing: 16))
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.sheet, in: .rect(cornerRadius: 16))
            .overlay { RoundedRectangle(cornerRadius: 16).strokeBorder(Color.line) }
            .padding(.horizontal, 8)
            .opacity(reader.conversation == nil && reader.failure == nil ? 0 : 1)
        }
        .foregroundStyle(Color.ink)
        .background(Color.frame)
        .navigationTitle(reader.conversation?.subject ?? "")
        .toolbarTitleDisplayMode(.inline)
        .toolbar(removing: .title)
        .toolbar { ReaderToolbar(reader: reader, list: list, answer: answer) }
        .onDisappear { reader.isShown = false }
        .task {
            await reader.load()
            await list.refresh()
        }
    }
}
