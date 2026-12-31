import Foundation

extension MailRule {
    var field: TabEditor.Field {
        switch self {
        case .from: .from
        case .subject: .subject
        case .list: .list
        }
    }

    /// The person's name where one is known, else what it goes by.
    var words: String {
        switch self {
        case .from(let address, let name): name ?? address
        case .subject(let words): words
        case .list(let list): list
        }
    }

    /// Who it is about, unless that is a whole domain.
    var person: Person? {
        guard case .from(let address, let name) = self, address.contains("@"),
            var person = typedPeople(people: [], typed: address, finished: true).people.first else { return nil }
        if let name { (person.name, person.initial) = (name, name.prefix(1).uppercased()) }
        return person
    }
}
