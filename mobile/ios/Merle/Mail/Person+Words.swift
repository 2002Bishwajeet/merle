import Foundation

extension Person {
    /// The first of their names: "Paola" of "Paola Conti", or the address of someone without one.
    var given: String {
        guard name != email else { return email }
        return (try? PersonNameComponents(name))?.givenName ?? name
    }

    var domain: String { email.split(separator: "@").last.map(String.init) ?? email }
}
