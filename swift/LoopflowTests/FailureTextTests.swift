import Foundation
import Loopflow
import Testing

struct FailureTextTests {
    @Test func errorOriginDeterminesWhereTheSameStringAppears() {
        let message = "Connection refused"
        #expect(FailureText(RegistryQueryError(message)) == .sentence(message))
        #expect(FailureText(RegistryQueryError(machine: message)) == .machine(message))
        #expect(FailureText(ServerError(code: "invalid", message: message, data: .null)) == .machine(message))
        let error = POSIXError(.EACCES)
        #expect(FailureText(error) == .machine(error.localizedDescription))
    }

    @Test func uncertainWriteKeepsItsDiagnosticVerbatim() {
        let diagnostic = "rpc: EOF\n  while committing"
        let failure = FailureText(ServerError(code: "outcome_unknown", message: diagnostic, data: .null))
        #expect(failure.sentence == "It may have happened; refresh before retrying.")
        #expect(failure.machine == diagnostic)
        #expect(failure.line == "It may have happened; refresh before retrying. " + diagnostic)
        #expect(FailureText.both(sentence: "unreachable", machine: diagnostic).line == "unreachable: " + diagnostic)
    }
}
