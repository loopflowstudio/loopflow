q=.lf/scratch/qa2
zsh "$q/act.sh" "$1" > "$q/$1-act.log" 2>&1 &
pid=$!
zsh "$q/parent.sh" "$1" || { kill "$pid" 2>/dev/null; exit 1; }
wait "$pid"; rc=$?
cat "$q/$1-act.log"
grep 'CHILD POLICIES' "$q/$1.log"
exit "$rc"
