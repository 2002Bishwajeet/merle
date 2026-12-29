import SwiftUI

/// A mailbox: its name, the Inbox's tabs, and its conversations by day.
struct MailListView: View {
    let list: MailList
    let open: (UInt64) -> Void
    @State private var choosesMailbox = false
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        content
            .foregroundStyle(Color.ink)
            .background(Color.frame)
            .toolbar(.hidden, for: .navigationBar)
            .sheet(isPresented: $choosesMailbox) { MailboxesView(list: list) }
    }

    @ViewBuilder private var content: some View {
        switch list.phase {
        case .opening:
            Color.frame.ignoresSafeArea()
        case .failed(let reason):
            VStack(alignment: .leading, spacing: 8) {
                Text("Merle can't open your mail").font(.title2.weight(.semibold))
                Text(reason).font(.subheadline).foregroundStyle(Color.mute)
            }
            .padding(24)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        case .ready:
            // The largest text needs the whole screen, so there the heading scrolls away with the list.
            List {
                if textSize.isAccessibilitySize { heading.plainRow() }
                if list.lines.isEmpty, let folder = list.folder {
                    QuietView(folder: folder, keepsMail: list.folders.contains { $0.role == .archive }).plainRow()
                }
                // One container a line: a bare `switch` has List build every line to count its rows.
                ForEach(list.lines) { item in
                    VStack(spacing: 0) { line(item) }
                        .swipeActions(edge: .trailing) { archive(item) }
                        .plainRow()
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .environment(\.defaultMinListRowHeight, 0)
            .safeAreaInset(edge: .top, spacing: 0) {
                if !textSize.isAccessibilitySize { heading.background(Color.frame) }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) { bottomBar }
            .refreshable { await list.refresh() }
        }
    }

    @ViewBuilder private func line(_ line: MailList.Line) -> some View {
        switch line.id {
        case .day(let day):
            Text(day.dayHeading)
                .font(.footnote.weight(.medium))
                .foregroundStyle(Color.mute)
                .padding(EdgeInsets(top: 6, leading: 24, bottom: 4, trailing: 24))
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityAddTraits(.isHeader)
        case .thread(let id):
            let row = list.rows[id]
            Button { open(id) } label: { ThreadRow(thread: row) }
                .buttonStyle(RowButtonStyle())
                .padding(.horizontal, 4)
                .task(id: row == nil) { await list.show(line.position) }
        }
    }

    @ViewBuilder private func archive(_ line: MailList.Line) -> some View {
        if case .thread(let id) = line.id, list.folder?.canArchive == true {
            Button { Task { await list.archive(id) } } label: { Label("Archive", image: "archive") }.tint(.swipe)
        }
    }

    private var heading: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 0) {
                    Button { choosesMailbox = true } label: {
                        HStack(spacing: 6) {
                            Text(list.folder?.title ?? "").font(.title.bold())
                            Icon("chevron-down", size: 20).foregroundStyle(Color.mute)
                        }
                        .frame(minHeight: 44)
                        .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint("Chooses a mailbox")
                    .accessibilityAddTraits(.isHeader)
                    Text(status).font(.subheadline.monospacedDigit()).foregroundStyle(Color.mute).padding(.top, -4)
                }
                Spacer(minLength: 0)
                if let account = list.account { Avatar(account.person, size: 36) }
            }
            .padding(EdgeInsets(top: 0, leading: 24, bottom: 4, trailing: 24))
            if list.folder?.role == .inbox, list.tabs.count > 1 {
                TabStrip(tabs: list.tabs, selected: list.tab) { tab in Task { await list.choose(tab) } }
            }
        }
        .padding(.bottom, 8)
    }

    private var status: String {
        guard let folder = list.folder else { return "" }
        let unread = folder.unread == 0 ? String(localized: "All read") : String(localized: "\(folder.unread) unread")
        guard let updated = folder.updated else { return unread }
        let time = updated.formatted(date: .omitted, time: .shortened)
        return Calendar.current.isDateInToday(updated)
            ? String(localized: "\(unread), updated \(time)")
            : String(localized: "\(unread), updated \(updated.shortDay)")
    }

    private var bottomBar: some View {
        HStack(spacing: 12) {
            Button { list.notBuilt("Search") } label: {
                HStack(spacing: 10) {
                    Icon("search", size: 20)
                    Text("Search mail").lineLimit(1).minimumScaleFactor(0.6)
                    Spacer(minLength: 0)
                }
                .foregroundStyle(Color.mute)
                .padding(EdgeInsets(top: 8, leading: 16, bottom: 8, trailing: 16))
                .frame(minHeight: 48)
                .background(Color.field, in: .rect(cornerRadius: 12))
            }
            .buttonStyle(.plain)
            Button { list.notBuilt("Compose") } label: {
                Icon("square-pen")
                    .foregroundStyle(Color.ctaInk)
                    .padding(12)
                    .frame(minWidth: 48, minHeight: 48)
                    .background(Color.cta, in: .rect(cornerRadius: 12))
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Compose")
        }
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
        .padding(EdgeInsets(top: 8, leading: 24, bottom: 8, trailing: 24))
        .background(Color.frame)
        .overlay(alignment: .top) { Color.line.frame(height: 1) }
    }
}

private extension View {
    func plainRow() -> some View {
        listRowInsets(EdgeInsets()).listRowSeparator(.hidden).listRowBackground(Color.clear)
    }
}

struct TabStrip: View {
    let tabs: [InboxTab]
    let selected: InboxTab?
    let choose: (InboxTab) -> Void

    var body: some View {
        ScrollViewReader { scroll in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 0) {
                    ForEach(tabs, id: \.id) { tab in
                        let isSelected = tab == selected
                        Button { choose(tab) } label: {
                            Text(tab.name)
                                .font(.subheadline.weight(isSelected ? .semibold : .medium))
                                .foregroundStyle(isSelected ? Color.ink : Color.mute)
                                .frame(minHeight: 44)
                                .overlay(alignment: .bottom) { if isSelected { Color.cta.frame(height: 2) } }
                                .padding(.horizontal, 12)
                                .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(isSelected ? .isSelected : [])
                        .id(tab.id)
                    }
                }
                .padding(.horizontal, 12)
            }
            .onChange(of: selected?.id) { _, id in withAnimation(.easeOut(duration: 0.18)) { scroll.scrollTo(id) } }
        }
        .mask {
            HStack(spacing: 0) {
                Color.black
                LinearGradient(colors: [.black, .clear], startPoint: .leading, endPoint: .trailing).frame(width: 48)
            }
        }
    }
}

struct ThreadRow: View {
    let thread: ThreadSummary?
    @Environment(\.dynamicTypeSize) private var textSize

    private var unread: Bool { thread?.unread == true }
    private var weight: Font.Weight { unread ? .semibold : .regular }

    var body: some View {
        Group {
            if textSize.isAccessibilitySize { large } else { usual }
        }
        .padding(.horizontal, 20)
        .overlay(alignment: .topLeading) {
            if unread {
                Circle().fill(Color.cta).frame(width: 8, height: 8).padding(EdgeInsets(top: 32, leading: 4, bottom: 0, trailing: 0))
            }
        }
        .redacted(reason: thread == nil ? .placeholder : [])
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(spoken)
        .accessibilityAddTraits(.isButton)
    }

    private var usual: some View {
        HStack(spacing: 12) {
            if let thread { Avatar(thread.person) } else { Circle().fill(Color.field).frame(width: 40, height: 40) }
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    name.lineLimit(1)
                    if let thread, thread.messages > 1 {
                        Text(thread.messages, format: .number).font(.footnote).foregroundStyle(Color.mute)
                    }
                    Spacer(minLength: 0)
                    if thread?.starred == true { Icon("star-fill", size: 14).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 2 } }
                    time
                }
                (subject + Text("  ") + Text(preview).foregroundStyle(Color.mute)).font(.subheadline).lineLimit(1)
            }
        }
        .frame(minHeight: 72)
    }

    /// The largest text has a line for each thing, and no avatar or preview.
    private var large: some View {
        VStack(alignment: .leading, spacing: 4) {
            name.lineLimit(2)
            time
            subject.font(.subheadline).lineLimit(3)
        }
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var name: some View { Text(thread?.person.name ?? "Someone").fontWeight(weight) }
    private var subject: Text { Text(thread?.subject ?? String(localized: "No subject")).fontWeight(weight) }
    private var preview: String {
        guard let thread else { return "The start of the message" }
        return thread.encrypted ? String(localized: "Encrypted message") : thread.snippet
    }

    private var time: some View {
        Text(thread?.date?.formatted(date: .omitted, time: .shortened) ?? "")
            .font(.footnote.monospacedDigit())
            .foregroundStyle(unread ? Color.ink : Color.mute)
            .fixedSize()
    }

    private var spoken: String {
        guard let thread else { return "" }
        return [
            unread ? String(localized: "Unread") : nil,
            thread.person.name,
            thread.subject ?? String(localized: "No subject"),
            preview,
            thread.date?.formatted(date: .omitted, time: .shortened),
            thread.messages > 1 ? String(localized: "\(thread.messages) messages") : nil,
            thread.starred ? String(localized: "Starred") : nil,
        ].compactMap(\.self).filter { !$0.isEmpty }.joined(separator: ", ")
    }
}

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
