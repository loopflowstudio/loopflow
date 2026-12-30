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

    @Test func unavailableWatchPreservesRegistryGuidance() {
        let registry = RegistryQueryError("Open Loopflow.", machine: "Connection refused")
        let watch = ServerWatchUnavailable(FailureText(registry))
        #expect(FailureText(watch) == .sentence("Open Loopflow.", machine: "Connection refused"))
        #expect(watch.localizedDescription == registry.localizedDescription)
    }

    @Test func uncertainWriteKeepsItsDiagnosticVerbatim() {
        let diagnostic = "rpc: EOF\n  while committing"
        let failure = FailureText(ServerError(code: "outcome_unknown", message: diagnostic, data: .null))
        let guidance = "The request may have gone through; refresh before retrying."
        #expect(failure == .sentence(guidance, machine: diagnostic))
        #expect(failure.line == guidance + " " + diagnostic)
        #expect(FailureText.sentence("unreachable", machine: diagnostic).line == "unreachable: " + diagnostic)
    }
}
