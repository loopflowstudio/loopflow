import LoopflowDesign
import Foundation
import Loopflow
import SwiftUI
import LoopflowMobile

@MainActor
@Observable
final class MachineConnection {
    private(set) var feed: TaskFeed?
    private var machineTheme = MachineTheme.defaults

    var themeNotice: ThemeNotice? { machineTheme.notice }
    func theme(dark: Bool) -> ThemeDefinition { machineTheme.resolved.theme(dark: dark) }

    func connect(_ client: RemoteMobileClient) {
        feed?.invalidate()
        let cached = UserDefaults.standard.data(forKey: client.themeKey)
        machineTheme = cached.flatMap { try? RawJSON($0).decode(MachineThemeAnswer.self).read() } ?? .defaults
        feed = TaskFeed(client: client)
    }

    func refreshTheme() async -> String? {
        guard let client = feed?.client else { return nil }
        do {
            let raw = try await client.machineTheme()
            guard !Task.isCancelled else { return nil }
            return rememberTheme(raw, from: client)
        } catch {
            guard feed?.client === client, !Task.isCancelled else { return nil }
            return machineConnectionMessage(error)
        }
    }

    @discardableResult
    func rememberTheme(_ raw: RawJSON, from client: RemoteMobileClient) -> String? {
        guard feed?.client === client else { return nil }
        guard let answer = try? raw.decode(MachineThemeAnswer.self) else {
            return "Update lf on your Machine to check theme files."
        }
        UserDefaults.standard.set(raw.bytes, forKey: client.themeKey)
        machineTheme = answer.read()
        return nil
    }

    func restore() throws {
        if feed == nil, let saved = try MachineKeychain.load() {
            connect(RemoteMobileClient(savedMachine: saved))
        }
    }

    func forget(_ current: TaskFeed) throws {
        guard current === feed else { return }
        try current.forget()
        try MachineKeychain.forget()
        UserDefaults.standard.removeObject(forKey: current.client.themeKey)
        machineTheme = .defaults
        feed = nil
    }
}

private extension RemoteMobileClient {
    var themeKey: String { "theme-\(machineID)" }
}

/// The app's root: the paired Machine's Tasks in that Machine's theme, or pairing in Loopflow's.
struct MachineConnectionView: View {
    @State private(set) var connection = MachineConnection()
    @State private var showingTheme = false
    @State private var changingAddress = false
    @State private var error: String?
    @State private var keyboard = HardwareKeyboardObserver()
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        let theme = connection.theme(dark: colorScheme == .dark)
        Group {
            if let feed = connection.feed {
                MobileDeckView(feed: feed, machineMenu: machineMenu(for: feed))
                    .task(id: scenePhase == .active) {
                        if scenePhase == .active { _ = await connection.refreshTheme() }
                    }
                    .id(ObjectIdentifier(feed))
            } else {
                MachineAddressView(replacing: nil) { connection.connect(RemoteMobileClient(savedMachine: $0)) }
            }
        }
        .sheet(isPresented: $showingTheme) {
            if let notice = connection.themeNotice {
                MachineThemeNoticeView(notice: notice, check: connection.refreshTheme)
                    .presentationDetents([.medium, .large])
            }
        }
        .onChange(of: connection.themeNotice == nil) { _, clean in
            if clean { showingTheme = false }
        }
        .sheet(isPresented: $changingAddress) {
            if let savedMachine = connection.feed?.client.savedMachine {
                MachineAddressView(replacing: savedMachine) { replacement in
                    connection.connect(RemoteMobileClient(savedMachine: replacement))
                    changingAddress = false
                }
            }
        }
        .task {
            do { try connection.restore() }
            catch { self.error = error.localizedDescription }
        }
        .alert("Machine connection", isPresented: Binding(
            get: { error != nil },
            set: { if !$0 { error = nil } }
        )) {
            Button("OK") { error = nil }
        } message: { Text(error ?? "") }
        .environment(\.theme, theme)
        .environment(\.palette, theme.palette)
        .environment(\.hardwareKeyboardConnected, keyboard.connected)
        .environment(\.colorScheme, theme.colorScheme)
    }

    private func machineMenu(for feed: TaskFeed) -> MachineMenu {
        MachineMenu(
            themeProblem: connection.themeNotice.map { notice in
                Notice.Action(notice.title) { showingTheme = connection.themeNotice != nil }
            },
            changeAddress: { changingAddress = true },
            forget: {
                do { try connection.forget(feed) }
                catch { self.error = "Couldn’t finish deleting this Machine’s saved data. Try Forget Machine again." }
            }
        )
    }
}

struct MachineAddressView: View {
    let replacing: SavedMachine?
    let onConnected: (SavedMachine) -> Void
    @State private var endpoint: URL?
    @State private var address = ""
    @State private var enteringAddress = false
    @FocusState private var addressFocused: Bool
    @State private var connecting = false
    @State private var scanning = false
    @State private var error: String?
    @State private var operation: Task<Void, Never>?
    @Environment(\.dismiss) private var dismiss
    @Environment(\.theme) private var theme

    var body: some View {
        NavigationStack {
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: Spacing.xxl) {
                        if replacing == nil && !enteringAddress {
                            Text("Your work,\nwithin reach.")
                                .font(Typography.lede)
                        }
                        Text(enteringAddress
                            ? "Enter or paste the Tailscale address shown in Desktop’s Mobile settings."
                            : replacing == nil
                            ? "Connect to your Loopflow Machine to open Work and continue conversations."
                            : "Scan the new code in Desktop’s Mobile settings. Your saved connection stays until the new address is verified.")
                            .font(Typography.text)
                            .foregroundStyle(theme.palette.textSecondary)
                        if let replacing {
                            Text(replacing.endpoint.absoluteString)
                                .font(Typography.meta)
                                .foregroundStyle(theme.palette.textSecondary)
                                .textSelection(.enabled)
                        } else if !enteringAddress {
                            VStack(alignment: .leading, spacing: Spacing.md) {
                                Label("Sign in to the same Tailscale account on both devices.", systemImage: "1.circle")
                                Label("On your Mac, open Loopflow → Settings → Mobile.", systemImage: "2.circle")
                                Label("Enable mobile access, then scan its code here.", systemImage: "3.circle")
                            }
                            .font(Typography.text)
                        }
                        if let endpoint, !enteringAddress {
                            Label(endpoint.host ?? "Machine", systemImage: "desktopcomputer")
                                .font(Typography.textStrong)
                            Text(endpoint.absoluteString)
                                .font(Typography.meta)
                                .foregroundStyle(theme.palette.textSecondary)
                                .textSelection(.enabled)
                            Button {
                                connect(endpoint)
                            } label: {
                                HStack {
                                    if connecting { ProgressView() }
                                    Text(connecting ? "Connecting…" : (replacing == nil ? "Connect Machine" : "Update address"))
                                }
                            }
                            .buttonStyle(LoopflowButtonStyle(.accent))
                            .disabled(connecting)
                            Button("Scan another code") { scanning = true }.buttonStyle(LoopflowButtonStyle()).disabled(connecting)
                        } else if !enteringAddress {
                            Button { scanning = true } label: {
                                Label("Scan QR code", systemImage: "qrcode.viewfinder")
                            }
                            .buttonStyle(LoopflowButtonStyle(.accent))
                        }
                        if enteringAddress {
                            TextField("machine.tailnet.ts.net", text: $address)
                                .textSelectionTint()
                                .textContentType(.URL)
                                .keyboardType(.URL)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                                .font(Typography.text)
                                .padding(.horizontal, Spacing.md)
                                .frame(minHeight: HitTarget.touch)
                                .background(theme.palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.pane))
                                .overlay(RoundedRectangle(cornerRadius: CornerRadius.pane).stroke(theme.palette.border))
                                .focused($addressFocused)
                                .submitLabel(.continue)
                                .onSubmit { accept(address) }
                                .accessibilityLabel("Machine address")
                        } else {
                            Button("Enter address") {
                                address = endpoint?.absoluteString ?? address
                                enteringAddress = true
                                addressFocused = true
                            }
                            .buttonStyle(LoopflowButtonStyle())
                            .disabled(connecting)
                        }
                        if let error {
                            Text(error)
                                .font(Typography.text)
                                .foregroundStyle(theme.palette.textSecondary)
                                .accessibilityLabel("Connection issue: \(error)")
                                .id("machine-connection-error")
                        }
                        Text("Your Sessions run on your Machine. This phone connects through your private Tailscale network.")
                            .font(Typography.meta)
                            .foregroundStyle(theme.palette.textSecondary)
                    }
                    .padding(Spacing.xxl)
                }
                .background(theme.palette.background)
                .safeAreaInset(edge: .bottom) {
                    if enteringAddress {
                        VStack(spacing: Spacing.sm) {
                            Button("Continue") { accept(address) }
                            .buttonStyle(LoopflowButtonStyle(.accent))
                            .disabled(connecting || address.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                            .accessibilityIdentifier("machine-address-continue")
                            Button("Scan QR code instead") { scanning = true }
                                .buttonStyle(LoopflowButtonStyle())
                                .disabled(connecting)
                        }
                        .padding(Spacing.lg)
                        .background(theme.palette.background)
                    }
                }
                .onChange(of: error) { _, value in
                    if value != nil {
                        withAnimation { proxy.scrollTo("machine-connection-error", anchor: .bottom) }
                    }
                }
            }
            .navigationTitle(enteringAddress ? "Machine address" : replacing == nil ? "Loopflow" : "Change address")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if replacing != nil {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Cancel") { operation?.cancel(); dismiss() }
                    }
                }
            }
        }
        .tint(theme.palette.accentInk)
        .foregroundStyle(theme.palette.text)
        .sheet(isPresented: $scanning) {
            MachineCodeScanner(accept: { scanned in
                endpoint = scanned
                enteringAddress = false
                addressFocused = false
                error = nil
                scanning = false
            }, enterAddress: {
                scanning = false
                enteringAddress = true
                addressFocused = true
            })
        }
        .interactiveDismissDisabled(connecting)
        .onDisappear { operation?.cancel() }
    }

    private func accept(_ text: String) {
        guard !connecting else { return }
        addressFocused = false
        do {
            endpoint = try MachineAddress.decode(text)
            enteringAddress = false
            error = nil
        } catch {
            endpoint = nil
            self.error = "Enter the Tailscale address shown in Desktop’s Mobile settings."
        }
    }

    private func connect(_ endpoint: URL) {
        guard !connecting else { return }
        connecting = true
        error = nil
        operation = Task {
            defer { connecting = false; operation = nil }
            do {
                let connected = try await RemoteMobileClient.connect(endpoint: endpoint, replacing: replacing)
                try Task.checkCancellation()
                try MachineKeychain.save(connected)
                onConnected(connected)
            } catch {
                if !Task.isCancelled { self.error = machineConnectionMessage(error) }
            }
        }
    }
}
