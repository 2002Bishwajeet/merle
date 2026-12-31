import Foundation

/// The message being written over the mail. What comes of it can't wait for a view: the app may have left the screen.
extension Session {
    func write(isUndone: Bool = false, _ begin: () async throws -> Writing) async {
        do { try await show(begin(), isUndone: isUndone) } catch { toast = Toast(text: error.words) }
    }

    func show(_ writing: Writing, isUndone: Bool = false) async throws {
        guard let list else { return }
        let opened = try await Composer(writing, mail: list.mail)
        let id = opened.draft.id
        // A forward that had to get its files comes late: it never takes the place of what is being written now.
        if let composer {
            // Undo was tapped twice.
            if composer.draft.id == id { return }
            guard isUndone || opened.isTakenBack else { return }
            forget(id)
            let subject = opened.subject.isEmpty ? String(localized: "No subject") : opened.subject
            composer.problem = String(localized: "“\(subject)” won't be sent. It's in Drafts.")
            await opened.close()
            await list.mail.wake()
            return await list.refresh()
        }
        opened.refusal = forget(id)
        // Whoever undid it knows.
        if isUndone { opened.isTakenBack = false }
        opened.ended = { [weak self] in self?.ended(id, $0) }
        unfinished = id
        composer = opened
        toast = nil
    }

    /// Goes on with the message that was being written when the app was ended.
    func goOn() async {
        guard let id = unfinished else { return }
        unfinished = nil
        // Gone when nothing had been written in it yet.
        if let writing = try? await list?.mail.draft(id) { try? await show(writing) }
    }

    /// Undoes what `toast` says. A message opens again.
    func undo(_ toast: Toast) async {
        guard let list, toast.id == list.toast?.id else { return }
        if let draft = toast.draft {
            list.toast = nil
            return await write(isUndone: true) { try await list.mail.draft(draft) }
        }
        await list.undo(toast)
        if list.toast == nil { self.toast = nil }
    }

    private func ended(_ draft: UInt64, _ ending: Composer.Ending) {
        composer = nil
        unfinished = nil
        switch ending {
        case .sent(let leaves): handedOver(draft, leaves: leaves)
        case .scheduled(let time): toast = Toast(text: String(localized: "Scheduled for \(time.inSentence)"), draft: draft)
        case .inDrafts: toast = Toast(text: String(localized: "Saved in Drafts"))
        case .gone: toast = nil
        }
        Task {
            // Only now, so that its "Sent" comes after "Sending".
            await list?.mail.wake()
            await list?.refresh()
        }
    }

    private var unfinished: UInt64? {
        get { UserDefaults.standard.object(forKey: "writing") as? UInt64 }
        set { UserDefaults.standard.set(newValue, forKey: "writing") }
    }
}
