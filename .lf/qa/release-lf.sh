#!/bin/sh
# Run the branch lf against the demo repository with an isolated home.
Q=/tmp/lf-qa-1220
for v in $(env | grep '^LF_' | cut -d= -f1); do unset "$v"; done
export HOME=$Q/home LF_HOME=$Q/lfhome QA_STATE=$Q/state QA_LF="${QA_LF:?set QA_LF to the branch target/debug/lf}"
export PATH="$Q/bin:/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin"
cd "${QA_CWD:-$Q/repo}" && exec "$QA_LF" "$@" < /dev/null
