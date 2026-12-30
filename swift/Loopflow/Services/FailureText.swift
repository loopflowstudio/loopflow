import Foundation

/// Keep recovery copy separate from the diagnostic someone may need to copy.
public enum FailureText: Hashable, Sendable {
    case sentence(String)
    case machine(String)
    case both(sentence: String, machine: String)

    public init(_ error: any Error) {
        switch error {
        case let error as RegistryQueryError:
            self = error.failure
        case let error as ServerWatchUnavailable:
            self = error.failure
        case let error as ServerError:
            self = error.mayHaveHappened
                ? .both(sentence: ServerError.uncertainOutcome, machine: error.message)
                : .machine(error.message)
        default:
            self = .machine(error.localizedDescription)
        }
    }

    public var sentence: String? {
        switch self {
        case .sentence(let text), .both(let text, _): text
        case .machine: nil
        }
    }

    public var machine: String? {
        switch self {
        case .machine(let text), .both(_, let text): text
        case .sentence: nil
        }
    }

    /// For surfaces with room for only one string, such as a tooltip.
    public var line: String {
        switch self {
        case .sentence(let text), .machine(let text):
            return text
        case .both(let sentence, let machine):
            let separator = sentence.last.map { ".!?".contains($0) } == true ? " " : ": "
            return sentence + separator + machine
        }
    }
}
