// Measure theme import over a folder of Ghostty themes. From the repository root:
//   T=swift/LoopflowDesign/Tokens; D=$(mktemp -d); cp .lf/scratch/measure.swift $D/main.swift   # top-level code needs main.swift
//   swiftc -O -o /tmp/measure $D/main.swift $T/BrandColors.swift $T/ThemeDefinition.swift $T/ThemeFile.swift $T/GhosttyThemeMapping.swift
//   /tmp/measure "$PWD/swift/LoopflowDesign" /Applications/Ghostty.app/Contents/Resources/ghostty/themes
// "after: applies" counts files with no readability errors; before the change it prints one STILL FAILS line per refused file.
import Foundation
extension Bundle {
    static var loopflowDesignResources: Bundle { Bundle(path: CommandLine.arguments[1])! }
}
func rules(_ theme: ThemeDefinition) -> [String: Double] {
    let p = theme.palette.definition
    var worst: [String: Double] = [:]
    func note(_ k: String, _ v: Double) { worst[k] = min(worst[k] ?? .infinity, v) }
    for tone in [p.successTone, p.failureTone] {
        note("A text on diff line fill", p.text.contrast(tone.fillRGB))
        note("B changed word ink on its 18% fill", tone.inkRGB.contrast(tone.fillRGB.mixed(with: tone.inkRGB, amount: 0.18)))
    }
    note("C text on selected diff line (focus 24%)", p.text.contrast(p.stage.mixed(with: p.accentInk, amount: 0.24)))
    note("D focus ring on selected Work row", p.accentInk.contrast(p.workSelectedFill))
    note("E selected Work row vs surface", p.workSelectedFill.contrast(p.surface))
    note("F cursor vs terminal background", theme.terminal.cursor.contrast(theme.terminal.background))
    note("G selection bg vs terminal background", theme.terminal.selectionBackground.contrast(theme.terminal.background))
    return worst
}
let bars: [String: Double] = ["A text on diff line fill": 4.5, "B changed word ink on its 18% fill": 4.5, "C text on selected diff line (focus 24%)": 4.5, "D focus ring on selected Work row": 3, "E selected Work row vs surface": 1.25, "F cursor vs terminal background": 3, "G selection bg vs terminal background": 1.25]
func report(_ label: String, _ themes: [ThemeDefinition]) {
    print("== \(label): \(themes.count)")
    for (k, bar) in bars.sorted(by: { $0.key < $1.key }) {
        let values = themes.map { (rules($0)[k]!, $0.name) }.sorted { $0.0 < $1.0 }
        let failing = values.filter { $0.0 < bar }.count
        print(String(format: "%@  bar %.2f  failing %d  min %.2f (%@)  median %.2f", k, bar, failing, values[0].0, values[0].1, values[values.count / 2].0))
    }
}
report("builtins", ThemeDefinition.builtins)
let dir = URL(fileURLWithPath: CommandLine.arguments[2], isDirectory: true)
let imported = try ThemeFile.directory(dir).compactMap { try? ThemeFile.read($0).theme }
report("ghostty imports", imported)
// which keys files state
var missing: [String: Int] = [:]
for url in try ThemeFile.directory(dir) {
    let s = try String(contentsOf: url, encoding: .utf8)
    for k in ["cursor-color", "cursor-text", "selection-background", "selection-foreground"] where !s.contains("\n\(k) ") && !s.hasPrefix("\(k) ") { missing[k, default: 0] += 1 }
}
print("files not stating:", missing)
var clean = 0, repaired = 0, kinds: [String: Int] = [:]
for url in try ThemeFile.directory(dir) {
    let f = try ThemeFile.read(url)
    if f.theme.readabilityErrors.isEmpty { clean += 1 } else { print("STILL FAILS", url.lastPathComponent, f.theme.readabilityErrors.prefix(2)) }
    let r = f.diagnostics.filter { $0.hasPrefix("Repaired") }
    if !r.isEmpty { repaired += 1 }
    for x in r { kinds[String(x.split(separator: " ")[1]), default: 0] += 1 }
    if ["GitHub Light Default", "Catppuccin Latte", "Alien Blood"].contains(url.lastPathComponent) { print(url.lastPathComponent, r) }
}
print("after: applies", clean, "of", imported.count, "repaired files", repaired, kinds)
// totality sweep: gray/colored grounds x inks, sparse files
var bad = 0, n = 0
let vals: [UInt32] = [0x000000, 0x1a1a1a, 0x404040, 0x6f6f6f, 0x777777, 0x808080, 0x8c8c8c, 0xb0b0b0, 0xe8e8e8, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0x7a5c00, 0x5c2d91]
func hex(_ v: UInt32) -> String { String(format: "%06X", v) }
for bg in vals { for fg in vals { for c in vals { for sb in [vals[0], vals[5], vals[9], vals[10]] {
    for sparse in [true, false] {
    n += 1
    let text = sparse ? "background=\(hex(bg))\nforeground=\(hex(fg))" : "background=\(hex(bg))\nforeground=\(hex(fg))\ncursor-color=\(hex(c))\ncursor-text=\(hex(fg))\nselection-background=\(hex(sb))\nselection-foreground=\(hex(c))\npalette=4=\(hex(c))\npalette=1=\(hex(sb))"
    let t = try ThemeFile.parse(Data(text.utf8), name: "x").theme
    if !t.readabilityErrors.isEmpty { bad += 1; if bad < 6 { print("SWEEP FAIL", text.replacingOccurrences(of: "\n", with: " "), t.readabilityErrors.prefix(2)) } }
    }
}}}}
print("sweep", n, "bad", bad)
