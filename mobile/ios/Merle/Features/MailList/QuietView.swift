import SwiftUI

/// A mailbox with nothing in it, in the desktop's words and with its etching (crates/app/src/quiet.rs).
struct QuietView: View {
    let folder: Folder
    let keepsMail: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(headline).font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
            if let line { Text(line).font(.subheadline).foregroundStyle(Color.mute) }
            if let etching {
                Etching(name: etching)
                    .frame(maxWidth: folder.role == .inbox ? .infinity : 220, maxHeight: 320, alignment: .bottomTrailing)
                    .frame(maxWidth: .infinity, alignment: .trailing)
                    .padding(.top, folder.role == .inbox ? 96 : 40)
                    .padding(.horizontal, folder.role == .inbox ? -24 : 0)
            }
        }
        .padding(EdgeInsets(top: 24, leading: 24, bottom: 24, trailing: 24))
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var headline: LocalizedStringKey {
        switch folder.role {
        case .inbox: "No mail waiting."
        case .sent: "Nothing in Sent."
        case .drafts: "Nothing half-written."
        case .archive: "Nothing filed away."
        case .junk: "Nothing caught."
        case .trash: "Nothing thrown out."
        case .other: "Nothing in \(folder.name)."
        }
    }

    private var line: LocalizedStringKey? {
        switch folder.role {
        case .inbox: keepsMail ? "What you kept is in Archive." : nil
        case .sent: "A copy of every letter you send is kept here."
        case .drafts: "Close a letter before sending it and it waits here."
        case .archive: "Archive a letter to keep it here."
        case .junk: "Mail that looks like junk lands here for you to check."
        case .trash: "Deleted mail lands here. You can still move it back."
        case .other: nil
        }
    }

    private var etching: String? {
        switch folder.role {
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
