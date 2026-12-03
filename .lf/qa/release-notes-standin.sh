#!/bin/sh
# Stand-in notes writer: the release asks `lf` to write notes from the context file.
set -eu
cp "$LF_RELEASE_NOTES_CONTEXT" "$QA_STATE/notes-context.json"
v=$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$LF_RELEASE_NOTES_CONTEXT")
printf '# v%s\n\n- Fix retry backoff.\n' "$v" > "$LF_RELEASE_NOTES_OUTPUT"
