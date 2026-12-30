set -e
test ! -e swift/LoopflowTests/ServerErrorDemo.swift
cp .lf/scratch/ServerErrorDemo.swift swift/LoopflowTests/
trap 'rm -f swift/LoopflowTests/ServerErrorDemo.swift' EXIT
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') DEMO_PATH="$PWD/.lf/scratch/live" swift test --disable-sandbox --package-path swift --filter ServerErrorDemo < /dev/null
