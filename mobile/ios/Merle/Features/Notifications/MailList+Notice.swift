extension MailList {
    /// The folder where the email a notification is about can still be read; nil once its conversation is gone from there.
    func folder(of email: NoticeEmail) async -> Folder? {
        guard let folder = folders.first(where: { $0.id == email.folder }),
            let conversation = try? await mail.conversation(email.thread, in: folder),
            conversation.messages.contains(where: { $0.folder == folder.id })
        else { return nil }
        return folder
    }
}
