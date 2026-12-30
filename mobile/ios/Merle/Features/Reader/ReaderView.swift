import SwiftUI

/// A conversation: its letters on one white sheet, which runs under the system's glass bars.
struct ReaderView: View {
    @State var reader: Reader
    let list: MailList
    let answer: (UInt64, AnswerKind) -> Void
    @State private var position = ScrollPosition(idType: UInt64.self)

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let failure = reader.failure {
                    FailureLine(words: failure).padding(.bottom, 12)
                }
                if let conversation = reader.conversation {
                    Text(conversation.subject ?? String(localized: "No subject"))
                        .font(.title2.weight(.semibold))
                        .textSelection(.enabled)
                        .accessibilityAddTraits(.isHeader)
                        .padding(.bottom, 8)
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(reader.parts) { ReaderPart(part: $0, reader: reader, list: list) }
                    }
                    .scrollTargetLayout()
                }
            }
            .padding(EdgeInsets(top: 20, leading: 16, bottom: 12, trailing: 16))
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.sheet, in: .rect(cornerRadius: 16))
            .overlay { RoundedRectangle(cornerRadius: 16).strokeBorder(Color.line) }
            .padding(.horizontal, 8)
            .opacity(reader.conversation == nil && reader.failure == nil ? 0 : 1)
        }
        .scrollPosition($position, anchor: .top)
        .onChange(of: reader.conversation == nil) {
            if let message = reader.message, message != reader.parts.first?.id { position.scrollTo(id: message, anchor: .top) }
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
