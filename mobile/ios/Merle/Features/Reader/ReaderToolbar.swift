import SwiftUI

/// What to do with a conversation: the star above it; filing it on the left below, answering it on the right.
struct ReaderToolbar: ToolbarContent {
    let reader: Reader
    let list: MailList
    let answer: (AnswerKind) -> Void
    let leave: (@escaping () async -> Void) -> Void
    let choose: (MoreChoice) -> Void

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
                Button("Archive", image: .archive) { leave { await list.act(.archive, on: [reader.chosen]) } }
            }
            if reader.folder.canTrash {
                Button("Delete", image: .trash) { leave { await list.act(.trash, on: [reader.chosen]) } }
            }
            Menu("More", image: .ellipsis) { MoreActions(reader: reader, choose: choose) }.menuOrder(.fixed)
        }
        ToolbarSpacer(.flexible, placement: .bottomBar)
        ToolbarItemGroup(placement: .bottomBar) {
            if (reader.newest?.correspondents ?? 0) > 1 {
                Button("Reply") { answer(.reply) }
                Button("Reply all") { answer(.replyAll) }
            } else {
                Button("Reply", image: .reply) { answer(.reply) }.labelStyle(.titleAndIcon)
            }
        }
    }

    private func star() {
        Task {
            await reader.star()
            await list.refresh()
        }
    }
}
