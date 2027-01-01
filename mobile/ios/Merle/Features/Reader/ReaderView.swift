import QuickLook
import SwiftUI

/// A conversation: its letters on one white sheet, which runs under the system's glass bars.
struct ReaderView: View {
    @State var reader: Reader
    let list: MailList
    let session: Session
    let answer: (UInt64, AnswerKind) -> Void
    @State private var position = ScrollPosition(idType: UInt64.self)
    @State private var picksDate = false
    @State private var picksPlace = false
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
                    Text(conversation.subject ?? .noSubject)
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
            .onCard()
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
        .toolbar { ReaderToolbar(reader: reader, list: list, answer: answerNewest, leave: leave, choose: perform) }
        .bottomBarGone(session.composer?.isShown == true)
        .offeringTimes()
        .sheet(isPresented: $picksDate) {
            TimeSheet(title: "Snooze until…", action: "Snooze", picksDate: true) {
                try await list.snooze([reader.chosen], until: $0)
                dismiss()
            }
        }
        .sheet(isPresented: $picksPlace) {
            MoveView(list: list, chosen: [reader.chosen]) { action in
                picksPlace = false
                leave { await list.act(action, on: [reader.chosen]) }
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
        .onAppear { reader.isShown = true }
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
    private var printing: LocalizedStringKey { "Print “\(reader.newest?.subject ?? .noSubject)”?" }

    private func perform(_ choice: MoreChoice) {
        switch choice {
        case .answer(let kind): answerNewest(kind)
        case .snooze(let time): leave { await list.attempt { try await list.snooze([reader.chosen], until: time) } }
        case .pickDate: picksDate = true
        case .pickPlace: picksPlace = true
        case .markUnread:
            leave {
                await reader.markUnread()
                await list.refresh()
            }
        case .unsubscribe: asksToUnsubscribe = true
        case .junk: leave { await list.act(.junk, on: [reader.chosen]) }
        case .notJunk: leave { await list.act(.notJunk, on: [reader.chosen]) }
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
