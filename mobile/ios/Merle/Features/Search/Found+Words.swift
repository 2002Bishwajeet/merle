import Foundation

extension Found {
    /// Whether a server is being asked, or is as soon as the typing rests or the end of the list comes near.
    var isSearching: Bool { !asking.isEmpty || (!results.unfinished.isEmpty && refusals.isEmpty) }

    /// How many there are, above them.
    var counts: [String] {
        var lines: [String] = []
        if countHere > 0 { lines.append(inflected("^[\(countHere) message](inflect: true) on this iPhone")) }
        if countAdded > 0 { lines.append(inflected("^[\(countAdded) message](inflect: true) from the server")) }
        if results.anyWord, countHere > 0 {
            lines.append(String(localized: "No message on this iPhone has all of these words. Showing messages with any of them."))
        }
        return lines
    }

    /// Where a list would have been. A server that couldn't be asked may still have some.
    var nothing: String {
        results.unfinished.isEmpty ? String(localized: "Nothing for “\(text)”") : String(localized: "Nothing on this iPhone for “\(text)”")
    }

    /// How far the servers got, below them.
    var outcome: [String] {
        if results.unfinished.isEmpty, isAnswered {
            return [ids.isEmpty ? String(localized: "The server has nothing for it either.") : String(localized: "The server has no more matches.")]
        }
        return (isAnswered ? [] : [String(localized: "Only mail on this iPhone was searched.")]) + Set(refusals.values).sorted()
    }

    private func inflected(_ words: String.LocalizationValue) -> String { String(AttributedString(localized: words).characters) }
}
