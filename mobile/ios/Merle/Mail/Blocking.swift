import Foundation

/// Does `work`, which waits for the network, on a thread that may wait: Swift's own are as few as the processor's cores.
func blocking<Result: Sendable>(_ work: @escaping @Sendable () throws -> Result) async throws -> Result {
    try await withCheckedThrowingContinuation { answer in
        DispatchQueue.global(qos: .userInitiated).async { answer.resume(with: .init(catching: work)) }
    }
}
