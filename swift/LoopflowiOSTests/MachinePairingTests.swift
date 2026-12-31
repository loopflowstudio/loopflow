import Foundation
import Loopflow
import LoopflowDesign
import SwiftUI
import ViewInspector
import XCTest
@testable import LoopflowiOS
@testable import LoopflowMobile

@MainActor
final class MachinePairingTests: XCTestCase {
    func testSetupKeepsTheServersRecoveryInstructions() {
        let message = "Update Loopflow on the Machine: this app needs a newer server protocol."
        let error = ServerError(code: "incompatible", failure: .sentence(message), data: .null)
        XCTAssertEqual(machineConnectionMessage(error), .sentence(message))
        XCTAssertEqual(machineConnectionMessage(RegistryQueryError("This address belongs to another Machine")),
                       .sentence("This address belongs to another Machine"))
    }

    func testUnconfirmedWriteKeepsItsLocalExplanation() {
        let error = UnconfirmedWrite("The Machine did not confirm your reply.")
        XCTAssertEqual(machineConnectionMessage(error), error.failure)
    }

    func testOlderServerNamesTheInstallationToUpdate() throws {
        let url = try XCTUnwrap(Bundle(for: Self.self).url(forResource: "error", withExtension: "json", subdirectory: "server"))
        guard case .error(nil, let error) = try ServerMessage(line: Data(contentsOf: url)) else {
            return XCTFail("Expected the older server's handshake refusal")
        }
        XCTAssertEqual(error.data["update"], .string("server"))
        XCTAssertEqual(error.code, .incompatible)
        XCTAssertTrue(machineConnectionMessage(error).sentence?.contains("update the selected installation") == true)
    }

    func testSetupDistinguishesOfflineDiscoveryReachabilityAndCertificateFailures() {
        let offline = machineConnectionMessage(URLError(.notConnectedToInternet))
        let discovery = machineConnectionMessage(URLError(.cannotFindHost))
        let unreachable = machineConnectionMessage(URLError(.cannotConnectToHost))
        let certificate = machineConnectionMessage(URLError(.serverCertificateUntrusted))
        XCTAssertTrue(offline.sentence?.contains("Wi-Fi or cellular") == true)
        XCTAssertTrue(discovery.sentence?.contains("check the address") == true)
        XCTAssertTrue(unreachable.sentence?.contains("awake") == true)
        XCTAssertTrue(certificate.sentence?.contains("HTTPS certificate") == true)
        XCTAssertEqual(Set([offline, discovery, unreachable, certificate]).count, 4)
    }

    func testLocalMobileSetupCodecMatchesTheBackendFixture() throws {
        let bundle = Bundle(for: Self.self)
        let replyURL = try XCTUnwrap(bundle.url(forResource: "remote", withExtension: "json", subdirectory: "server"))
        guard case .response("mobile-1", _, let result, _) = try ServerMessage(line: Data(contentsOf: replyURL)) else {
            return XCTFail("Expected listener configuration")
        }
        let configuration = try result.fields()["configuration"]?.decode(MachineMobileConfiguration?.self)
        XCTAssertEqual(configuration?.endpoint, "https://host.tail.ts.net:8443")
    }
    func testAddressPreservesThePrivateEndpointAndRejectsOtherDestinations() throws {
        let endpoint = try MachineAddress.decode(" machine.example.ts.net:8443/ ")
        let url = try MachineAddress.socketURL(endpoint: endpoint, path: "/v1/machine")
        XCTAssertEqual(url.absoluteString, "wss://machine.example.ts.net:8443/v1/machine")
        for invalid in ["http://machine.example.ts.net", "https://example.com",
                        "https://machine.example.ts.net.attacker.com", "https://user@machine.example.ts.net",
                        "https://machine.example.ts.net/path", "https://machine.example.ts.net?token=secret",
                        "https://machine.example.ts.net#fragment", "", "{\"ticket\":\"old\"}",
                        "https://machine.example.ts.net:0", "https://machine.example.ts.net:65536",
                        String(repeating: "a", count: 2049)] {
            XCTAssertThrowsError(try MachineAddress.decode(invalid), invalid)
        }
    }

    func testChangeAddressKeepsTheSavedConnectionAndOffersQRFirst() async throws {
        let previous = try MachineKeychain.load()
        let saved = SavedMachine(endpoint: try MachineAddress.decode("macbook.example.ts.net:8443"), machineID: "original-machine")
        let form = MachineAddressView(replacing: saved) { _ in XCTFail("Opening the form cannot change the connection") }
        XCTAssertNoThrow(try form.inspect().find(text: saved.endpoint.absoluteString))
        XCTAssertNoThrow(try form.inspect().find(button: "Scan QR code"))
        XCTAssertNoThrow(try form.inspect().find(button: "Enter address"))
        XCTAssertThrowsError(try form.inspect().find(button: "Update address"), "Verify an entered address before offering to connect")
        for (name, theme, size) in [("light", ThemeDefinition.light, DynamicTypeSize.large),
                                    ("dark", .dark, .large), ("large-text", .light, .accessibility3)] {
            let view = form.scene(theme).environment(\.dynamicTypeSize, size)
            try await capture(view, name: "change-machine-address-\(name)")
        }
        XCTAssertEqual(try MachineKeychain.load()?.endpoint, previous?.endpoint)
        XCTAssertEqual(try MachineKeychain.load()?.machineID, previous?.machineID)
    }

    func testKeychainPreservesTheVerifiedMachineWithoutACredential() throws {
        let previous = try MachineKeychain.load()
        defer {
            do {
                if let previous { try MachineKeychain.save(previous) }
                else { try MachineKeychain.forget() }
            } catch { XCTFail("Could not restore the simulator's previous Machine connection") }
        }
        let saved = SavedMachine(endpoint: try MachineAddress.decode("machine.example.ts.net"), machineID: "test-machine")
        try MachineKeychain.save(saved)
        XCTAssertEqual(try MachineKeychain.load()?.machineID, "test-machine")
        XCTAssertEqual(try MachineKeychain.load()?.endpoint, saved.endpoint)
        let fields = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(saved)) as? [String: Any])
        XCTAssertEqual(Set(fields.keys), ["endpoint", "machineID"])
        try MachineKeychain.forget()
        XCTAssertNil(try MachineKeychain.load())
    }
}
