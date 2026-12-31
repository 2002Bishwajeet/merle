import Foundation

extension Leaving {
    var heading: String {
        switch self {
        case .at(let time): time.timeHeading
        case .whenOnline: String(localized: "When online")
        case .onItsWay: String(localized: "Sending")
        }
    }
}
