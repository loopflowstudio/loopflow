import Foundation

public protocol StructuredError: LocalizedError {
    var failure: FailureText { get }
}

extension StructuredError {
    public var errorDescription: String? { failure.line }
}

/// The app stopped waiting for a write without receiving a conclusive answer.
public struct UnconfirmedWrite: StructuredError, Equatable, Sendable {
    public let failure: FailureText

    public init(_ sentence: String) { failure = .sentence(sentence) }
}

extension Error {
    /// A resend loop stopped waiting, or a Machine answered without establishing a refusal.
    public var leavesWriteUnconfirmed: Bool {
        if let server = self as? ServerError { return !server.isDefiniteRefusal }
        return self is UnconfirmedWrite
    }
}

/// Keep recovery copy separate from the diagnostic someone may need to copy.
public enum FailureText: Hashable, Sendable {
    case sentence(String, machine: String? = nil)
    case machine(String)

    public init(_ error: any Error) {
        self = (error as? any StructuredError)?.failure ?? .machine(error.localizedDescription)
    }

    public var sentence: String? {
        if case .sentence(let text, _) = self { text } else { nil }
    }

    public var machine: String? {
        switch self {
        case .machine(let text): text
        case .sentence(_, let text): text
        }
    }

    static func join(_ lead: String, _ detail: String?) -> String {
        guard let detail else { return lead }
        let separator = lead.last.map { ".!?".contains($0) } == true ? " " : ": "
        return lead + separator + detail
    }

    /// For surfaces with room for only one string, such as a tooltip.
    public var line: String {
        switch self {
        case .machine(let text): text
        case .sentence(let sentence, let machine): Self.join(sentence, machine)
        }
    }
}
