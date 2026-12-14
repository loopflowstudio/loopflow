#!/bin/bash
LF=$PWD/target/debug/lf; D=$(cat .lf/scratch/qa-home.txt)
l(){ (cd $D && env -i HOME=$D LF_HOME=$D PATH=$(dirname $LF):/usr/bin:/bin "$LF" "$@" 2>&1); }
h(){ sqlite3 "file:$D/loopflow.db?mode=ro" "select count(*),(select count(*) from tracker_actions),(select count(*) from runs),(select count(*) from held_terminals),(select public_name from machines limit 1) from agent_sessions"; }
echo "-- before"; h; sha256sum $D/loopflow.db | cut -c1-16
echo "-- hold"; l server hold; echo rc=$?
echo "-- install server"; l install server | tail -3
sleep 5
echo "-- status"; l server status | head -3
for c in "machine doctor" "work list" "session ls" "ready" "machine state" "config show" "work create x" "run --help"; do echo "== $c"; l $c | head -14; done
echo "-- after"; h; ls $D
