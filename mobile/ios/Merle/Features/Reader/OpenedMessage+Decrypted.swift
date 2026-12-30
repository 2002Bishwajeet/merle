extension OpenedMessage {
    /// Whether it came encrypted and is readable here.
    var isDecrypted: Bool {
        protection?.facts.contains { $0.kind == .encryption && $0.tone == .good } == true
    }
}
