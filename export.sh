set -e
result=$(ls -dt swift/.build/ios/Logs/Test/*.xcresult | head -1)
xcrun xcresulttool export attachments --path "$result" --output-path ".lf/scratch/$1" >.lf/scratch/export.log
ls ".lf/scratch/$1" | head
head -c 520 ".lf/scratch/$1/manifest.json"
