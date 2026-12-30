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

    @Test func noticesAndCalloutsUseTheSameLine() {
        let registry = RegistryQueryError("Open Loopflow.", machine: "Connection refused")
        let errors: [any Error] = [
            registry,
            ServerWatchUnavailable(registry.failure),
            ServerError(code: "outcome_unknown", message: "No reply", data: .null),
            ServerError(code: "busy", message: "Try later", data: .null),
            POSIXError(.EACCES),
        ]
        for error in errors {
            #expect(FailureText(error).line == error.localizedDescription)
        }
    }

    @Test func uncertainWriteKeepsItsDiagnosticVerbatim() {
        let diagnostic = "rpc: EOF\n  while committing"
        let failure = FailureText(ServerError(code: "outcome_unknown", message: diagnostic, data: .null))
        #expect(failure.sentence == "The request may have gone through; refresh before retrying.")
        #expect(failure.machine == diagnostic)
        #expect(failure.line == "The request may have gone through; refresh before retrying. " + diagnostic)
        #expect(FailureText.sentence("unreachable", machine: diagnostic).line == "unreachable: " + diagnostic)
    }
}
