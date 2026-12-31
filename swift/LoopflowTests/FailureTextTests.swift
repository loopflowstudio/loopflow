import Foundation
import Loopflow
import Testing

struct FailureTextTests {
    @Test func errorOriginDeterminesWhereTheSameStringAppears() {
        let message = "Connection refused"
        #expect(FailureText(RegistryQueryError(message)) == .sentence(message))
        #expect(FailureText(RegistryQueryError(machine: message)) == .machine(message))
        #expect(FailureText(ServerError(code: "invalid", failure: .machine(message), data: .null)) == .machine(message))
        let error = POSIXError(.EACCES)
        #expect(FailureText(error) == .machine(error.localizedDescription))
    }

    @Test func onlyLocalUncertaintyOrAnInconclusiveMachineAnswerLeavesAWriteUnconfirmed() {
        let local = UnconfirmedWrite("Loopflow stopped retrying after a day.")
        #expect(local.leavesWriteUnconfirmed)
        #expect(FailureText(local) == .sentence("Loopflow stopped retrying after a day."))
        #expect(!URLError(.notConnectedToInternet).leavesWriteUnconfirmed)
        for code in ["conflict", "outcome_unknown", "new_code"] {
            let error = ServerError(code: code, failure: .sentence("Check Work."), data: .null)
            #expect(error.leavesWriteUnconfirmed == (code != "conflict"))
        }
    }

    @Test func unavailableWatchPreservesRegistryGuidance() {
        let registry = RegistryQueryError("Open Loopflow.", machine: "Connection refused")
        let watch = ServerWatchUnavailable(FailureText(registry))
        #expect(FailureText(watch) == .sentence("Open Loopflow.", machine: "Connection refused"))
        #expect(watch.localizedDescription == registry.localizedDescription)
    }

    @Test func noticeKeepsTheLeadAndVerbatimDiagnosticSeparate() {
        let diagnostic = "rpc: EOF\n  while committing"
        let notice = Notice("File couldn’t be shown", failure: .machine(diagnostic))
        #expect(notice.text == "File couldn’t be shown")
        #expect(notice.machine == diagnostic)
        let failure = FailureText.sentence("Try again.", machine: diagnostic)
        #expect(failure.led(by: "File couldn’t be shown") == "File couldn’t be shown: Try again.")
        #expect(failure.led(by: "File missing?") == "File missing? Try again.")
    }

    @Test func singleLinePresentationKeepsTheDiagnosticVerbatim() {
        let diagnostic = "rpc: EOF\n  while committing"
        for guidance in ["Retry.", "Retry!", "Retry?"] {
            let failure = FailureText.sentence(guidance, machine: diagnostic)
            #expect(failure.line == guidance + " " + diagnostic)
        }
        #expect(FailureText.sentence("unreachable", machine: diagnostic).line == "unreachable: " + diagnostic)
    }
}
