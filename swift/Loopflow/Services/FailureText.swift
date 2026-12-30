import Foundation

/// Keep recovery copy separate from the diagnostic someone may need to copy.
public enum FailureText: Hashable, Sendable {
    case sentence(String, machine: String? = nil)
    case machine(String)

    public init(_ error: any Error) {
        switch error {
        case let error as RegistryQueryError:
            self = error.failure
        case let error as ServerWatchUnavailable:
            self = error.failure
        case let error as ServerError:
            self = error.mayHaveHappened
                ? .sentence(ServerError.uncertainOutcome, machine: error.message)
                : .machine(error.message)
        default:
            self = .machine(error.localizedDescription)
        }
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

    /// For surfaces with room for only one string, such as a tooltip.
    public var line: String {
        switch self {
        case .sentence(let text, nil), .machine(let text):
            return text
        case .sentence(let sentence, let machine?):
            let separator = sentence.last.map { ".!?".contains($0) } == true ? " " : ": "
            return sentence + separator + machine
        }
    }
}
