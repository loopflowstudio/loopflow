import AppKit
import Loopflow
import LoopflowDesign
import SwiftUI

struct MachineFileAccess: View {
    let model: ScopedSettingsModel
    let highlightedKey: String?
    @State private var refresh = UUID()
    @Environment(\.palette) private var palette
    @Environment(\.openURL) private var openURL

    var body: some View {
        VStack(alignment: .leading) {
            switch model.fileAccess {
            case .success(nil):
                EmptyView()
            case .success(let access?):
                SettingsGroup(SettingsMatch.fileAccess.title) {
                    SettingRow("This Mac") {
                        if access.fullDisk != .granted, let url = access.settingsURL.flatMap(URL.init(string:)) {
                            Button("Open System Settings") { openURL(url) }
                        }
                    } details: {
                        if access.warning {
                            InlineCallout(access.sentence, tone: .warning)
                        } else {
                            Text(verbatim: access.sentence)
                                .foregroundStyle(access.fullDisk == .granted ? palette.textSecondary : palette.text)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
            case .failure(let error):
                InlineCallout("File access unavailable", machine: error.localizedDescription) {
                    Button("Refresh") { refresh = UUID() }
                }
            case nil:
                SectionHeading(SettingsMatch.fileAccess.title)
            }
        }
        .settingsRow(SettingsMatch.fileAccess.id, highlighted: highlightedKey)
        .task(id: refresh) { await model.refreshFileAccess() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            refresh = UUID()
        }
    }
}
