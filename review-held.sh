set -eu -o pipefail
setopt extendedglob
build=swift/.build/debug
frameworks=$(xcrun --show-sdk-platform-path)/Developer/Library/Frameworks
trial=$(mktemp -d)
trap 'rm "$trial/held.swift" "$trial/held"; rmdir "$trial"' EXIT
cat .lf/scratch/review-held.swift > "$trial/held.swift"
sed -n '/^private let taskID/,$p' swift/LoopflowTests/SessionTranscriptStreamTests.swift >> "$trial/held.swift"
swiftc -j 2 -plugin-path "$(xcode-select -p)/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/host/plugins/testing" -parse-as-library -target arm64-apple-macosx26.0 -I "$build/Modules" -F "$frameworks" -Xlinker -rpath -Xlinker "$frameworks" "$trial/held.swift" "$build"/Loopflow{,Mobile,Design}.build/(^ChatCheckpointCard).swift.o -o "$trial/held"
"$trial/held" | tee .lf/scratch/review-held.log
