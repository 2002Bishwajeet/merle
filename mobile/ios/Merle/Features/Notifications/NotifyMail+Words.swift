extension NotifyMail {
    var title: String {
        switch self {
        case .all: String(localized: "All new mail")
        case .primary: String(localized: "Primary only")
        case .nothing: String(localized: "Nothing")
        }
    }
}
