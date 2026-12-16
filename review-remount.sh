set -eu
build=swift/.build/debug
swiftc -j 2 -parse-as-library -target arm64-apple-macosx26.0 -I "$build/Modules" .lf/scratch/review-remount.swift "$build"/Loopflow{,Mobile,Design}.build/*.swift.o -o .lf/scratch/review-remount
.lf/scratch/review-remount
