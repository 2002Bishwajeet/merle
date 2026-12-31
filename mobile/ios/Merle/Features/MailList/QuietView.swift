import SwiftUI

/// A mailbox with nothing in it, in the desktop's words and with its etching (crates/app/src/quiet.rs).
struct QuietView: View {
    let headline: LocalizedStringKey
    var line: LocalizedStringKey?
    var etching: String?
    var isInbox = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(headline).font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
            if let line { Text(line).font(.subheadline).foregroundStyle(Color.mute) }
            if let etching {
                Etching(name: etching)
                    .frame(maxWidth: isInbox ? .infinity : 220, maxHeight: 320, alignment: .bottomTrailing)
                    .frame(maxWidth: .infinity, alignment: .trailing)
                    .padding(.top, isInbox ? 96 : 40)
                    .padding(.horizontal, isInbox ? -24 : 0)
            }
        }
        .padding(EdgeInsets(top: 24, leading: 24, bottom: 24, trailing: 24))
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

extension QuietView {
    static var scheduled: QuietView {
        QuietView(
            headline: "Nothing due to leave.", line: "Mail sent later or while offline waits here. Merle has to be open to send it.", etching: "clock"
        )
    }

    static var snoozed: QuietView {
        QuietView(headline: "Nothing set for later.", line: "Snooze a letter and it waits here until its time.", etching: "clock")
    }

    init(folder: Folder, keepsMail: Bool) {
        self.init(headline: folder.quiet, line: folder.quietLine(keepsMail: keepsMail), etching: folder.etching, isInbox: folder.role == .inbox)
    }
}

private extension Folder {
    var quiet: LocalizedStringKey {
        switch role {
        case .inbox: "No mail waiting."
        case .sent: "Nothing in Sent."
        case .drafts: "Nothing half-written."
        case .archive: "Nothing filed away."
        case .junk: "Nothing caught."
        case .trash: "Nothing thrown out."
        case .other: "Nothing in \(name)."
        }
    }

    func quietLine(keepsMail: Bool) -> LocalizedStringKey? {
        switch role {
        case .inbox: keepsMail ? "What you kept is in Archive." : nil
        case .sent: "A copy of every letter you send is kept here."
        case .drafts: "Close a letter before sending it and it waits here."
        case .archive: "Archive a letter to keep it here."
        case .junk: "Mail that looks like junk lands here for you to check."
        case .trash: "Deleted mail lands here. You can still move it back."
        case .other: nil
        }
    }

    var etching: String? {
        switch role {
        case .inbox: "birds"
        case .sent: "arch"
        case .drafts: "tracery"
        case .archive: "towers"
        case .junk: "stryge"
        case .trash: "smoke"
        case .other: nil
        }
    }
}
