import Foundation
import Observation
import PhotosUI
import SwiftUI

/// A message being written. What is typed is kept on the phone a few times a second, so nothing is lost when the
/// app ends.
@MainActor @Observable
final class Composer: Identifiable {
    enum Field: Hashable {
        case to, cc, bcc, subject, body

        static let recipients: [Field] = [.to, .cc, .bcc]
    }

    /// How the writing ended.
    enum Ending: Equatable {
        /// It can be undone until it `leaves`.
        case sent(leaves: Date)
        case scheduled(Date)
        case inDrafts, gone
    }

    /// The message as it was when it opened.
    let draft: Draft
    private(set) var people: [Field: [Person]]
    /// What is typed in an address field and isn't a person yet.
    var typed: [Field: String] = [:]
    var subject: String { didSet { if subject != oldValue { changed() } } }
    var body: AttributedString { didSet { if body != oldValue { changed() } } }
    var selection = AttributedTextSelection()
    private(set) var state: DraftState
    private(set) var suggestions: [Suggestion] = []
    /// Its page is there, or coming in.
    var isShown = false
    /// Why it wasn't sent, if it came back.
    var refusal: String?
    /// It was to go out by itself, and doesn't any more.
    var isTakenBack: Bool
    /// Why it can't be kept.
    private(set) var failure: String?
    /// Why what was just asked for didn't happen, to tell once.
    var problem: String?
    /// What is asked before it is sent as it is.
    var question: String?
    /// When to send it, if not now.
    private(set) var time: Date?
    /// Whether it is on its way out, which may wait for files. No other time can be chosen meanwhile.
    private(set) var isSending = false
    private(set) var recipients: [Recipient] = []
    /// The addresses whose keys are being looked for online.
    private(set) var searched: Set<String> = []
    /// Why no key came of looking, by address.
    private(set) var unfound: [String: String] = [:]
    private(set) var ending: Ending?
    /// Told how the writing ended.
    @ObservationIgnored var ended: (Ending) -> Void = { _ in }
    /// How many files are still being copied, some from iCloud. Send and Close wait for them.
    private(set) var attaching = 0

    private let writing: Writing
    private let mail: Mail
    private var isBehind = false
    private var keeping: Task<Void, Never>?
    private var copying: Task<Void, Never>?
    private var isEnding = false
    /// What `suggestions` were looked up for.
    private var looked = ""

    init(_ writing: Writing, mail: Mail) async throws {
        self.writing = writing
        self.mail = mail
        (draft, state, isTakenBack) = try await mail.with(writing) { (try $0.draft(), $0.state(), $0.takenBack()) }
        people = [.to: draft.fields.to, .cc: draft.fields.cc, .bcc: draft.fields.bcc]
        subject = draft.fields.subject
        body = AttributedString(draft.fields.body)
        selection = AttributedTextSelection(insertionPoint: body.startIndex)
    }

    // MARK: Keeping it

    private func changed() {
        isBehind = true
        guard keeping == nil else { return }
        keeping = Task {
            while isBehind {
                await keep()
                try? await Task.sleep(for: .milliseconds(300))
            }
            keeping = nil
        }
    }

    /// Everything typed was kept, and nothing goes on for it.
    var isResting: Bool { keeping == nil && !isBehind }

    /// Keeps the message as it is now.
    func keep() async {
        isBehind = false
        guard ending == nil else { return }
        let (people, typed, subject, body) = (people, typed, subject, body)
        do {
            state = try await mail.with(writing) {
                try $0.change(fields: DraftFields(people: people, typed: typed, subject: subject, body: body))
            }
            if failure != nil { failure = nil }
        } catch {
            failure = error.words
        }
    }

    // MARK: Who it goes to

    /// Takes in what was typed in `field`, and looks up who it may be the start of.
    func look(in field: Field) async {
        let words = typed[field] ?? ""
        let found = typedPeople(people: people[field] ?? [], typed: words, finished: false)
        let start = found.rest
        if start != words.trimmingCharacters(in: .whitespacesAndNewlines) {
            set(found.people, in: field, typed: start)
        } else if !start.isEmpty {
            changed()
        }
        let those = start.isEmpty ? [] : (try? await mail.with(writing) { try $0.suggest(typed: start) }) ?? []
        if !Task.isCancelled { (suggestions, looked) = (those, start) }
    }

    func add(_ person: Person, to field: Field) {
        let there = people[field] ?? []
        set(there.contains(person) ? there : there + [person], in: field)
    }

    /// Return takes the first suggestion for what is typed, unless that is an address already, or makes people of it.
    /// False when nothing is typed.
    func enter(in field: Field) -> Bool {
        let found = typedPeople(people: [], typed: typed[field] ?? "", finished: false)
        guard !found.rest.isEmpty || !found.people.isEmpty else { return false }
        if let first = suggestions.first, found.people.isEmpty, found.rest == looked, !found.whole {
            add(first.person, to: field)
        } else {
            leave(field)
        }
        return true
    }

    func remove(_ person: Person, from field: Field) {
        people[field]?.removeAll { $0 == person }
        changed()
    }

    /// Makes people of what is typed in `field`, which is left.
    func leave(_ field: Field) {
        guard let words = typed[field], !words.isEmpty else { return }
        set(typedPeople(people: people[field] ?? [], typed: words, finished: true).people, in: field)
    }

    private func set(_ everyone: [Person], in field: Field, typed rest: String = "") {
        people[field] = everyone
        typed[field] = rest
        suggestions = []
        changed()
    }

    // MARK: Who can read it

    func encrypt(_ on: Bool) async {
        await attempt { state = try await mail.with(writing) { try $0.setEncrypted(on: on) } }
    }

    /// Looks again at who has a key.
    func checkKeys() async {
        await keep()
        guard ending == nil else { return }
        await attempt { (state, recipients) = try await mail.with(writing) { (try $0.checkKeys(), $0.recipients()) } }
    }

    /// Asks online for a key of `person`, which goes on when the sheet it was asked in closes.
    func findKey(of person: Person) async {
        guard searched.insert(person.email).inserted else { return }
        defer { searched.remove(person.email) }
        unfound[person.email] = nil
        do { unfound[person.email] = try await mail.findKey(person.email) } catch { unfound[person.email] = error.words }
        await checkKeys()
    }

    func decide(_ decision: KeyDecision, on key: SenderKey) async {
        await attempt { try await mail.decide(decision, on: key) }
        await checkKeys()
    }

    // MARK: What goes with it

    func attach(_ file: URL) {
        attach { [mail, writing] in
            let isScoped = file.startAccessingSecurityScopedResource()
            defer { if isScoped { file.stopAccessingSecurityScopedResource() } }
            try await mail.attach(file, to: writing)
        }
    }

    func attach(_ photo: PhotosPickerItem) {
        attach { [mail, writing] in
            guard let file = try await photo.loadTransferable(type: PickedPhoto.self)?.file else {
                throw CocoaError(.fileReadUnknown)
            }
            defer { try? FileManager.default.removeItem(at: file.deletingLastPathComponent()) }
            try await mail.attach(file, to: writing)
        }
    }

    /// Copies one file after the other, each of them even when another fails.
    private func attach(_ copy: @escaping @MainActor () async throws -> Void) {
        attaching += 1
        copying = Task { [copying] in
            await copying?.value
            do {
                try await copy()
                // In turn with the other changes, so that an older state never comes after it.
                state = try await mail.with(writing) { $0.state() }
            } catch {
                problem = [problem, error.words].compactMap(\.self).joined(separator: "\n")
            }
            attaching -= 1
        }
    }

    /// Waits until every file picked is copied.
    func attached() async {
        while attaching > 0 { await copying?.value }
    }

    func detach(_ file: DraftFile) async {
        await attempt { state = try await mail.with(writing) { try $0.detach(file: file.id) } }
    }

    // MARK: The end

    /// Hands the message over to be sent, now or at `time`, unless something stops it or has to be asked first.
    func send(at time: Date? = nil, asItIs: Bool = false) async {
        guard !isSending else { return }
        isSending = true
        defer { isSending = false }
        self.time = time
        // As the user saw it, whatever comes of the files and the people taken in below.
        let isEncrypted = state.encrypted
        await attached()
        // A file that couldn't be attached is told first.
        guard problem == nil else { return }
        await end {
            Field.recipients.forEach(leave)
            await keep()
            guard failure == nil else { return nil }
            if let problem = state.problem {
                self.problem = problem
            } else if let question = try await mail.with(writing, { $0.question(encrypted: isEncrypted, asItIs: asItIs) }) {
                self.question = question
            } else {
                let leaves = try await mail.with(writing) { try $0.send(at: time) }
                return time == nil ? .sent(leaves: leaves) : .scheduled(leaves)
            }
            return nil
        }
    }

    func close() async {
        await attached()
        await end {
            await keep()
            return try await mail.with(writing) { try $0.putAway() } ? .inDrafts : .gone
        }
    }

    func discard() async {
        await end {
            try await mail.with(writing) { try $0.discard() }
            return .gone
        }
    }

    /// Ends the writing as `work` says, or goes on with it on `nil`. While one ending is under way no other begins.
    private func end(_ work: () async throws -> Ending?) async {
        guard ending == nil, !isEnding else { return }
        isEnding = true
        await attempt { ending = try await work() }
        isEnding = false
        if let ending { ended(ending) }
    }

    /// Whether it can be thrown away unasked: nothing is in it that its writer put there.
    func isBlank() async -> Bool {
        await keep()
        return failure == nil && attaching == 0 && state.blank
    }

    private func attempt(_ work: () async throws -> Void) async {
        do { try await work() } catch { problem = error.words }
    }
}

private extension DraftFields {
    init(people: [Composer.Field: [Person]], typed: [Composer.Field: String], subject: String, body: AttributedString) {
        // Whoever is still being typed goes along: the message may be closed in the middle of an address.
        let everyone = { (field: Composer.Field) in
            typedPeople(people: people[field] ?? [], typed: typed[field] ?? "", finished: true).people
        }
        self.init(to: everyone(.to), cc: everyone(.cc), bcc: everyone(.bcc), subject: subject, body: RichText(body))
    }
}
