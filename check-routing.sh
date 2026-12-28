set -eu
d=.lf/scratch
sed 's/nonisolated(nonsending) //g' swift/Loopflow/Models/TerminalHyperlink.swift > "$d/TerminalHyperlink.swift"
swiftc -frontend -parse $(git diff --name-only -- swift | grep -v TerminalHyperlink.swift) "$d/TerminalHyperlink.swift"
{
echo 'import SwiftUI
public struct TranscriptSession: Equatable, Sendable {}
enum ReviewPageItem { static func isCompiledPath(_ s:String)->Bool { false } }'
sed '/^extension MachineRef/,$d' swift/Loopflow/Models/Contract/ContractCoding.swift
sed -n '308,366p;478,501p' swift/Loopflow/Models/Contract/SessionTranscriptContract.swift
sed -n '/^func transcriptWithDirectories/,/^}/p' swift/LoopflowTests/SessionLinksTests.swift
echo '@MainActor struct Harness {
struct Reading { var value:ChatTranscript? }
struct Model { let reading:Reading }
let model: Model
struct Actions {
let openLink:(TerminalHyperlink)->Void
let openTask:((String)->Void)? = nil
let openPullRequest:(UInt64)->Void = { _ in }
}
let actions: Actions'
sed -n '/private func linkAction/,/^    }/p' swift/Loopflow/Views/Chat/SessionChatView.swift | sed 's/private func/func/'
cat <<'EOF'
}
@main struct Run {
@MainActor static func main() async {
let capped = transcriptWithDirectories("a","b","c","d","e","f","g","h","i","h")
precondition(capped.toolWorkingDirectories() == ["h","i","g","f","e","d","c","b"])
let t = transcriptWithDirectories("swift","rust")
let key = t.turns[0].items[1].key
var opened:[TerminalHyperlink]=[]
let h = Harness(model:.init(reading:.init(value:t)),actions:.init(openLink:{opened.append($0)}))
let open = h.linkAction(before:key)
open(MarkdownReference.file(path:"README.md",line:8).url!)
open(URL(string:"../AGENTS.md:12")!)
open(URL(string:"Package.swift:4")!)
open(URL(string:"Loopflow/Foo.swift:2")!)
let cwd = FileManager.default.currentDirectoryPath
func reference(_ link:TerminalHyperlink)->CheckoutFileReference {
 guard case .file(let f) = link, let ref=f.reference(in:cwd) else { fatalError("bad link: \\(link)") }
 return ref
}
let files=opened.map(reference)
print(files)
precondition(files.map(\.path)==["swift/README.md","AGENTS.md","swift/Package.swift","swift/Loopflow/Foo.swift"])
precondition(files.map(\.line)==[8,12,4,2])
for target in ["README.md","./Package.swift:4","./AGENTS.md:12"] {
 let ref=reference(.init(target:target, transcript:t, reportedDirectory:cwd))
 let path=await ref.resolvedPath { @Sendable in !FileManager.default.fileExists(atPath:$0) }
 print(target,path)
 precondition(path == (target=="README.md" ? "swift/README.md" : target.contains("Package") ? "swift/Package.swift" : "AGENTS.md"))
}
let shell=reference(.init(target:"README.md",transcript:nil,reportedDirectory:cwd))
precondition(shell.path=="README.md" && shell.fallbacks.isEmpty)
}
}
EOF
} > "$d/check-routing.swift"
swiftc -swift-version 6 "$d/check-routing.swift" "$d/TerminalHyperlink.swift" swift/Loopflow/Views/{Chat/ChatTranscript,MarkdownReference}.swift -o "$d/check-routing"
"$d/check-routing"
