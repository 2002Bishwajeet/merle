import UIKit

extension UIDevice {
    /// "iPhone18,1", as Apple numbers its models: the system tells no app what they are sold as.
    static var modelNumber: String {
        #if targetEnvironment(simulator)
        ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"] ?? current.model
        #else
        var system = utsname()
        uname(&system)
        return withUnsafeBytes(of: &system.machine) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
        #endif
    }
}
