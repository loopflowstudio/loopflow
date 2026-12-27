import LoopflowDesign
import AppKit
import SwiftUI
import Loopflow

struct ThemeEditor: View {
    let appearance: AppearanceStore
    @Environment(\.palette) private var palette

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.lg) {
            VStack(alignment: .leading, spacing: Spacing.xs) {
                Text(appearance.removingTheme.map { "Remove personal theme “\($0)”" } ?? appearance.selectedName)
                    .font(Typography.lede)
                    .accessibilityIdentifier("appearance-theme-name")
                ForEach(appearance.diagnostics, id: \.self) {
                    Text($0).font(Typography.meta).foregroundStyle(palette.textSecondary)
                }
            }
            if appearance.removingTheme == nil {
                colors("Surfaces", fields: [
                    ("Desk", \.desk), ("Background", \.background), ("Surface", \.surface), ("Muted surface", \.surfaceMuted),
                    ("Raised surface", \.surfaceElement), ("Border", \.border), ("Strong border", \.borderStrong),
                    ("Active border", \.borderActive), ("Shadow", \.shadow),
                ])
                colors("Text", fields: [
                    ("Body", \.text), ("Secondary", \.textSecondary), ("Tertiary", \.textTertiary),
                    ("Headings", \.emphasisInk), ("Links", \.linkInk),
                ])
                colors("Actions and focus", fields: [
                    ("Button", \.accent), ("Button hover", \.accentHover), ("Button pressed", \.accentPressed),
                    ("Button text", \.accentText), ("Action text and focus", \.accentInk),
                ])
                DisclosureGroup("Selection") {
                    colorGrid {
                        colorPicker("Row selection tint", \.selectionFill.rgb)
                        SettingRow("Row selection opacity") {
                            Slider(value: Binding(get: { appearance.selectedTheme.palette.definition.selectionFill.opacity }, set: { value in
                                appearance.editTheme { palette, _ in palette.selectionFill.opacity = value }
                            }), in: 0...1)
                            .tint(palette.accentInk)
                            .frame(maxWidth: 220)
                            .accessibilityLabel("Row selection opacity")
                        }
                        colorPicker("Text selection fill", \.workSelectedFill)
                        colorPicker("Text selection text", \.workSelectedText)
                    }
                }
                colors("Activity", fields: [
                    ("Working text", \.workingTone.inkRGB), ("Working fill", \.workingTone.fillRGB),
                    ("Available text", \.availableTone.inkRGB), ("Available fill", \.availableTone.fillRGB),
                    ("Warning text", \.warningTone.inkRGB), ("Warning fill", \.warningTone.fillRGB),
                    ("Error text", \.failureTone.inkRGB), ("Error fill", \.failureTone.fillRGB),
                    ("Success text", \.successTone.inkRGB), ("Success fill", \.successTone.fillRGB),
                    ("Stopped text", \.stoppedTone.inkRGB), ("Stopped fill", \.stoppedTone.fillRGB),
                ])
                colors("Diffs", fields: [
                    ("Added", \.diffAdded), ("Removed", \.diffRemoved),
                ])
                DisclosureGroup("Terminal") {
                    colorGrid {
                        ForEach(Array(terminalFields.enumerated()), id: \.offset) { _, field in
                            ThemeColorPicker(title: field.0, rgb: Binding(get: {
                                appearance.selectedTheme.terminal[keyPath: field.1]
                            }, set: { value in appearance.editTheme { _, terminal in terminal[keyPath: field.1] = value } }))
                        }
                    }
                    DisclosureGroup("ANSI colors (0–15)") { indexedColors(0..<16) }
                    DisclosureGroup("Extended colors (16–255)") { indexedColors(16..<256) }
                }
                Button(appearance.deleteRevertsToBuiltin ? "Revert \(appearance.selectedName) to built-in" : "Delete \(appearance.selectedName)") {
                    appearance.deleteTheme()
                }
                .accessibilityIdentifier("appearance-delete-theme")
            }
            ForEach(appearance.draftErrors, id: \.self) { InlineCallout("Theme cannot be applied", detail: $0) }
            HStack {
                Button("Cancel") { appearance.cancel() }.keyboardShortcut(.cancelAction)
                Button("Apply") { Task { await appearance.apply() } }
                    .buttonStyle(LoopflowButtonStyle(.accent))
                    .disabled(!appearance.canApply)
                    .keyboardShortcut(.defaultAction)
            }
        }
        .accessibilityIdentifier("appearance-theme-editor")
    }

    private let terminalFields: [(String, WritableKeyPath<TerminalPalette, ThemeRGB>)] = [
        ("Background", \.background), ("Foreground", \.foreground), ("Cursor", \.cursor),
        ("Cursor text", \.cursorText), ("Selection", \.selectionBackground), ("Selection text", \.selectionForeground),
    ]

    private func colors(_ title: String, fields: [(String, WritableKeyPath<PaletteDefinition, ThemeRGB>)]) -> some View {
        DisclosureGroup(title) {
            colorGrid {
                ForEach(Array(fields.enumerated()), id: \.offset) { _, field in
                    colorPicker(field.0, field.1)
                }
            }
        }
    }

    private func colorPicker(_ title: String, _ field: WritableKeyPath<PaletteDefinition, ThemeRGB>) -> some View {
        ThemeColorPicker(title: title, rgb: Binding(get: {
            appearance.selectedTheme.palette.definition[keyPath: field]
        }, set: { value in appearance.editTheme { palette, _ in palette[keyPath: field] = value } }))
    }

    private func indexedColors(_ indices: Range<Int>) -> some View {
        colorGrid {
            ForEach(indices, id: \.self) { index in
                ThemeColorPicker(title: "ANSI \(index)", rgb: Binding(get: {
                    appearance.selectedTheme.terminal.indexed[index]
                }, set: { value in appearance.editTheme { _, terminal in terminal.indexed[index] = value } }))
            }
        }
    }

    private func colorGrid<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], alignment: .leading, spacing: Spacing.sm, content: content)
            .padding(.vertical, Spacing.sm)
    }
}

private struct ThemeColorPicker: View {
    let title: String
    @Binding var rgb: ThemeRGB
    var body: some View {
        SettingRow(title) {
            Text(rgb.css).font(Typography.mono).textSelection(.enabled)
            ColorPicker(title, selection: Binding(get: { rgb.color }, set: { color in
                guard let color = NSColor(color).usingColorSpace(.sRGB) else { return }
                func channel(_ value: CGFloat) -> UInt32 {
                    UInt32((min(1, max(0, value)) * 255).rounded())
                }
                rgb = ThemeRGB(channel(color.redComponent) << 16 | channel(color.greenComponent) << 8 | channel(color.blueComponent))
            }), supportsOpacity: false)
            .labelsHidden()
        }
    }
}
