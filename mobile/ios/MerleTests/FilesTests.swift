import Foundation
import Testing

@testable import Merle

@MainActor
struct FilesTests {
    private let copies = FileCopies(folder: .temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory))

    /// What is in the folder of the copies, but for the empty folder of a file still on its way.
    private var left: [String] { (try? FileManager.default.subpathsOfDirectory(atPath: copies.folder.path)) ?? [] }

    private func files(of list: MailList) -> Files { Files(mail: list.mail, account: list.account.id, copies: copies) }

    private func place(_ name: String, in message: OpenedMessage) throws -> (place: Files.Place, file: AttachedFile) {
        let file = try #require(message.attachments.first { $0.name == name })
        return (Files.Place(message: message.id, file: file.id), file)
    }

    @Test(arguments: [Files.Purpose.open, .share])
    func aFileIsAloneInItsFolderAndGoneOnceItIsClosed(purpose: Files.Purpose) async throws {
        let list = try await samples()
        let message = try #require(try await open("Invoice 218", in: list).newest)
        let (place, file) = try place("Invoice 218.pdf", in: message)
        #expect(file.here && file.opens)
        #expect(file.detail.hasPrefix("PDF, ") && !file.detail.contains("server"))
        let files = files(of: list)
        await files.get(place, named: file.name, to: purpose)
        #expect(files.failure == nil && files.getting == nil)
        let copy = try #require(purpose == .open ? files.opened : files.shared?.url)
        #expect(copy.lastPathComponent == "Invoice 218.pdf")
        #expect(try Data(contentsOf: copy).starts(with: Data("%PDF".utf8)))
        #expect(left.count == 2, "\(left)")
        files.opened = nil
        files.shared = nil
        #expect(left.isEmpty, "\(left)")
    }

    @Test func aFileOnTheServerIsGotOnceAndThenIsHere() async throws {
        let list = try await signedIn(as: "files")
        let reader = try await open("The engine is ready", in: list)
        var message = try #require(reader.newest)
        #expect(message.attachments.map(\.name) == ["Programme.pdf", "Rehearsal.mov", "Setup.exe"])
        #expect(message.attachments.map(\.opens) == [true, true, false])
        let (_, file) = try place("Programme.pdf", in: message)
        #expect(!file.here && file.detail.hasSuffix(", on the server"))
        await reader.get(file, of: message, to: .open)
        #expect(reader.files.failure == nil)
        #expect(try Data(contentsOf: #require(reader.files.opened)).starts(with: Data("%PDF".utf8)))
        reader.files.opened = nil
        message = try #require(reader.newest)
        #expect(message.attachments.map(\.here) == [true, false, false])
    }

    @Test func aStoppedFileLeavesNothingAndDoesNotOpen() async throws {
        let list = try await signedIn(as: "files")
        let message = try #require(try await open("The engine is ready", in: list).newest)
        let (film, file) = try place("Rehearsal.mov", in: message)
        let files = files(of: list)
        let getting = Task { await files.get(film, named: file.name, to: .open) }
        try await until { files.written > 0 }
        #expect(files.getting == film && files.written < file.size)
        files.stop()
        #expect(files.getting == nil)
        let rest = await ContinuousClock().measure { await getting.value }
        #expect(files.opened == nil && files.failure == nil)
        #expect(rest < .seconds(4), "it went on: what was left takes 4.5 seconds")
        #expect(left.isEmpty, "\(left)")
    }

    @Test func askingAgainForTheFileOnItsWayLeavesItAlone() async throws {
        let list = try await signedIn(as: "files")
        let message = try #require(try await open("The engine is ready", in: list).newest)
        let film = try place("Rehearsal.mov", in: message).place
        let files = files(of: list)
        let first = Task { await files.get(film, named: "Rehearsal.mov", to: .open) }
        try await until { files.written > 0 }
        await files.get(film, named: "Rehearsal.mov", to: .share)
        #expect(files.getting == film && files.written > 0, "it began again")
        await first.value
        #expect(files.opened != nil && files.shared == nil)
    }

    @Test func anotherFileTakesThePlaceOfTheOneOnItsWay() async throws {
        let list = try await signedIn(as: "files")
        let message = try #require(try await open("The engine is ready", in: list).newest)
        let film = try place("Rehearsal.mov", in: message).place
        let (programme, file) = try place("Programme.pdf", in: message)
        let files = files(of: list)
        let first = Task { await files.get(film, named: "Rehearsal.mov", to: .open) }
        try await until { files.written > file.size }
        await files.get(programme, named: "Programme.pdf", to: .open)
        #expect(files.opened?.lastPathComponent == "Programme.pdf")
        await first.value
        #expect(files.opened?.lastPathComponent == "Programme.pdf" && files.failure == nil)
        #expect(files.written <= file.size, "it shows how far the film came")
        #expect(left.count == 2, "\(left)")
    }

    @Test func aFileThatCannotBeGotSaysWhy() async throws {
        let store = UUID().uuidString
        let list = try await signedIn(as: "files", store: store)
        let message = try #require(try await open("The engine is ready", in: list).newest)
        try Mail.passwords(of: store).remove(list.account.id)
        let (place, file) = try place("Programme.pdf", in: message)
        let files = files(of: list)
        await files.get(place, named: file.name, to: .open)
        #expect(files.failure?.place == place && files.failure?.words.contains("password") == true)
        #expect(files.opened == nil && files.getting == nil && left.isEmpty)
    }

    /// Without this line iOS ends the app when "Save Image" is chosen in the share sheet.
    @Test func theSystemMayBeAskedToSaveAPicture() {
        #expect(Bundle.main.object(forInfoDictionaryKey: "NSPhotoLibraryAddUsageDescription") != nil)
    }

    @Test func whatAnEndedAppLeftIsRemovedAtTheStart() async throws {
        try Data("left".utf8).write(to: copies.place(for: "Left.pdf"))
        #expect(left.count == 2)
        await Session(copies: copies) { try Mail.forTests() }.load()
        #expect(left.isEmpty)
    }
}
