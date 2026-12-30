import SwiftUI

/// What to do with a conversation: the star above it; filing it on the left below, answering it on the right.
struct ReaderToolbar: ToolbarContent {
    let reader: Reader
    let list: MailList
    let answer: (UInt64, AnswerKind) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some ToolbarContent {
        if let conversation = reader.conversation {
            ToolbarItem(placement: .topBarTrailing) {
                Button(
                    conversation.starred ? "Remove star" : "Star",
                    image: conversation.starred ? .starFill : .star,
                    action: star
                )
            }
        }
        ToolbarItemGroup(placement: .bottomBar) {
            if reader.folder.canArchive {
                Button("Archive", image: .archive) { leave { await list.archive(reader.thread, in: reader.folder) } }
            }
            if reader.folder.canTrash {
                Button("Delete", image: .trash) { leave { await list.trash(reader.thread, in: reader.folder) } }
            }
            Menu("More", image: .ellipsis) {
                Button("Forward", image: .forward) { answerNewest(.forward) }
                Button("Mark as unread") {
                    leave {
                        await reader.markUnread()
                        await list.refresh()
                    }
                }
            }
        }
        ToolbarSpacer(.flexible, placement: .bottomBar)
        ToolbarItemGroup(placement: .bottomBar) {
            if (reader.newest?.correspondents ?? 0) > 1 {
                Button("Reply") { answerNewest(.reply) }
                Button("Reply all") { answerNewest(.replyAll) }
            } else {
                Button("Reply", image: .reply) { answerNewest(.reply) }.labelStyle(.titleAndIcon)
            }
        }
    }

    private func star() {
        Task {
            await reader.star()
            await list.refresh()
        }
    }

    private func answerNewest(_ kind: AnswerKind) {
        if let newest = reader.conversation?.messages.last { answer(newest.id, kind) }
    }

    private func leave(_ work: @escaping () async -> Void) {
        dismiss()
        Task { await work() }
    }
}
