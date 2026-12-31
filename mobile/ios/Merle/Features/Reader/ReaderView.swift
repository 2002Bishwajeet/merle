import QuickLook
import SwiftUI

/// A conversation: its letters on one white sheet, which runs under the system's glass bars.
struct ReaderView: View {
    @State var reader: Reader
    let list: MailList
    let session: Session
    let answer: (UInt64, AnswerKind) -> Void
    @State private var position = ScrollPosition(idType: UInt64.self)
    @State private var showsMore = false
    @State private var chosen: MoreChoice?
    @State private var asksToUnsubscribe = false
    @State private var asksToPrint = false
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL

    var body: some View {
        @Bindable var files = reader.files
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
                        ForEach(reader.parts) { ReaderPart(part: $0, reader: reader, list: list, session: session) { perform(.notJunk) } }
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
        .toolbar { ReaderToolbar(reader: reader, list: list, answer: answerNewest, leave: leave) { showsMore = true } }
        // What was chosen waits for the sheet to go: nothing else can be shown until then.
        .sheet(isPresented: $showsMore, onDismiss: performChosen) {
            MoreView(reader: reader, folders: list.folders.filter { $0.account == reader.folder.account && $0.id != reader.folder.id }) {
                try await list.snooze(reader.thread, in: reader.folder, until: $0)
            } choose: {
                chosen = $0
                showsMore = false
            }
        }
        .alert(unsubscribing, isPresented: $asksToUnsubscribe, presenting: reader.here) { message in
            Button(message.unsubscribe?.button ?? "") { unsubscribe(from: message) }
            Button("Cancel", role: .cancel) {}
        } message: { Text($0.unsubscribe?.question ?? "") }
        .alert(printing, isPresented: $asksToPrint, presenting: reader.newest) { message in
            Button("Print…") { print(message) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in Text("This message was encrypted. The paper won't be: anyone who finds it can read it.") }
        .quickLookPreview($files.opened)
        .sheet(item: $files.shared) { copy in ShareSheet(file: copy.url) { files.shared = nil }.presentationDetents([.medium, .large]) }
        .onDisappear {
            reader.isShown = false
            files.stop()
        }
        .task {
            await reader.load()
            await list.refresh()
        }
    }

    private var unsubscribing: LocalizedStringKey { "Unsubscribe from \(reader.here?.sender.name ?? "")?" }
    private var printing: LocalizedStringKey { "Print “\(reader.newest?.subject ?? String(localized: "No subject"))”?" }

    private func performChosen() {
        if let chosen { perform(chosen) }
        chosen = nil
    }

    private func perform(_ choice: MoreChoice) {
        let (thread, folder) = (reader.thread, reader.folder)
        switch choice {
        case .answer(let kind): answerNewest(kind)
        case .snoozed: dismiss()
        case .move(let other): leave { await list.move(thread, in: folder, to: other) }
        case .markUnread:
            leave {
                await reader.markUnread()
                await list.refresh()
            }
        case .unsubscribe: asksToUnsubscribe = true
        case .junk: leave { await list.junk(thread, in: folder) }
        case .notJunk: leave { await list.notJunk(thread, in: folder) }
        case .print:
            guard let newest = reader.newest else { return }
            if newest.decrypted { asksToPrint = true } else { print(newest) }
        }
    }

    private func answerNewest(_ kind: AnswerKind) {
        if let newest = reader.conversation?.messages.last { answer(newest.id, kind) }
    }

    private func print(_ message: OpenedMessage) {
        Task {
            if await PaperMail(message).print(if: { reader.isShown }) { return }
            list.toast = Toast(text: String(localized: "This email couldn't be laid out for printing. Try again."))
        }
    }

    private func leave(_ work: @escaping () async -> Void) {
        dismiss()
        Task { await work() }
    }

    private func unsubscribe(from message: OpenedMessage) {
        if case .page(let address) = message.unsubscribe?.way {
            if let page = URL(string: address) { openURL(page) }
        } else {
            Task { await session.unsubscribe(from: message.id) }
        }
    }
}
