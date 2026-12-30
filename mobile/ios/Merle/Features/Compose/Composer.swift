import Foundation
import Observation
import SwiftUI

/// A message being written. What is typed is kept on the phone a few times a second, so nothing is lost when the
/// app ends.
@MainActor @Observable
final class Composer: Identifiable {
    enum Field: Hashable {
        case to, cc, bcc, subject, body
    }

    /// How the writing ended.
    enum Ending {
        case sent, inDrafts, gone
    }

    /// The message as it was when it opened.
    let draft: Draft
    private(set) var people: [Field: [Person]]
    /// What is typed in an address field and isn't a person yet.
    var typed: [Field: String] = [:]
    var subject: String { didSet { if subject != oldValue { changed() } } }
    var body: AttributedString { didSet { if body != oldValue { changed() } } }
    var selection = AttributedTextSelection()
    private(set) var files: [DraftFile]
    private(set) var state: DraftState
    private(set) var suggestions: [Suggestion] = []
    /// What went wrong with the message itself: it wasn't sent, or can't be kept.
    private(set) var failure: String?
    /// Why what was just asked for didn't happen, to tell once.
    var problem: String?
    /// Whether to send it as it is was asked.
    var asks = false
    private(set) var ending: Ending?

    private let writing: Writing
    private let mail: Mail
    private var isBehind = false
    private var keeping: Task<Void, Never>?

    /// Goes on with `writing`, which wasn't sent because of `refusal` if there is one.
    init(_ writing: Writing, mail: Mail, refusal: String? = nil) async throws {
        self.writing = writing
        self.mail = mail
        failure = refusal
        (draft, state) = try await mail.with(writing) { (try $0.draft(), $0.state()) }
        people = [.to: draft.fields.to, .cc: draft.fields.cc, .bcc: draft.fields.bcc]
        subject = draft.fields.subject
        body = AttributedString(draft.fields.body)
        files = draft.files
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

    /// Keeps the message as it is now.
    func keep() async {
        guard ending == nil else { return }
        isBehind = false
        let fields = fields
        do {
            state = try await mail.with(writing) { try $0.change(fields: fields) }
            if failure != nil { failure = nil }
        } catch {
            failure = error.words
        }
    }

    private var fields: DraftFields {
        // Whoever is still being typed goes along: the message may be closed in the middle of an address.
        let everyone = { [people, typed] (field: Field) in
            (people[field] ?? []) + typedPeople(typed: typed[field] ?? "", finished: true).people
        }
        return DraftFields(
            to: everyone(.to), cc: everyone(.cc), bcc: everyone(.bcc), subject: subject, body: RichText(body)
        )
    }

    // MARK: Who it goes to

    /// Takes in what was typed in `field`, and looks up who it may be the start of.
    func look(in field: Field) async {
        let found = typedPeople(typed: typed[field] ?? "", finished: false)
        if !found.people.isEmpty {
            people[field, default: []] += found.people
            typed[field] = found.rest.trimmingCharacters(in: .whitespaces)
        }
        if !found.people.isEmpty || !found.rest.isEmpty { changed() }
        let start = found.rest.trimmingCharacters(in: .whitespaces)
        let those = start.isEmpty ? [] : (try? await mail.with(writing) { try $0.suggest(typed: start) }) ?? []
        if !Task.isCancelled { suggestions = those }
    }

    func add(_ person: Person, to field: Field) {
        people[field, default: []].append(person)
        typed[field] = ""
        suggestions = []
        changed()
    }

    func remove(_ person: Person, from field: Field) {
        people[field]?.removeAll { $0 == person }
        changed()
    }

    /// Makes people of what is typed in `field`, which is left.
    func leave(_ field: Field) {
        people[field, default: []] += typedPeople(typed: typed[field] ?? "", finished: true).people
        typed[field] = ""
        suggestions = []
        changed()
    }

    // MARK: What goes with it

    func encrypt(_ on: Bool) async {
        await attempt { state = try await mail.with(writing) { try $0.setEncrypted(on: on) } }
    }

    func attach(_ file: URL) async {
        let isScoped = file.startAccessingSecurityScopedResource()
        defer { if isScoped { file.stopAccessingSecurityScopedResource() } }
        await attempt {
            let name = file.lastPathComponent
            let path = file.path(percentEncoded: false)
            let (attached, state) = try await mail.with(writing) { (try $0.attach(name: name, path: path), $0.state()) }
            files.append(attached)
            self.state = state
        }
    }

    func detach(_ file: DraftFile) async {
        await attempt {
            state = try await mail.with(writing) { try $0.detach(file: file.id) }
            files.removeAll { $0.id == file.id }
        }
    }

    // MARK: The end

    /// Hands the message over to be sent, unless something stops it or has to be asked first.
    func send(asItIs: Bool = false) async {
        [Field.to, .cc, .bcc].filter { typed[$0]?.isEmpty == false }.forEach(leave)
        await keep()
        guard failure == nil else { return }
        if let problem = state.problem {
            self.problem = problem
        } else if !asItIs, !state.questions.isEmpty {
            asks = true
        } else {
            await end { try $0.send() } as: { .sent }
        }
    }

    func close() async {
        await keep()
        await end { try $0.putAway() } as: { $0 ? .inDrafts : .gone }
    }

    func discard() async { await end { try $0.discard() } as: { .gone } }

    private func end<Result: Sendable>(
        _ work: @escaping @Sendable (Writing) throws -> Result, as ending: (Result) -> Ending
    ) async {
        await attempt { self.ending = ending(try await mail.with(writing, work)) }
    }

    /// Whether anything is in it that its writer put there.
    var isBlank: Bool { state.saved == nil && !isBehind && draft.fields.body.text.isEmpty && files.isEmpty }

    func fail(_ words: String) { problem = words }

    private func attempt(_ work: () async throws -> Void) async {
        do { try await work() } catch { problem = error.words }
    }
}
