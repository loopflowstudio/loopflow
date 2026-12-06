# Remote Machine update review

No findings in the registered update path. The route comes from the local
registry and uses bounded SSH with strict host keys and no agent forwarding.
The probe checks Machine identity before package lookup. The promotion script
checks the public entry again before staging, addresses the candidate's
promotion to that Machine, and checks the installed Machine and build on return.
Rental diagnostics discard raw SSH errors. Installation paths are checked and
single-quoted before shell interpolation. Resolving a symlink is only for
finding its app, not for choosing the replaceable CLI entry.

Package resolution stays with the existing GitHub release/CI path and
same-platform CLI fallback. The installer owns the shared-store lock and
preflight. Addressed private promotions check the selected store and refuse
bundle changes, without changing standalone private CLI copies. The shell test
covers identity, source revision, and refused promotion leaving the CLI in
place. The loopback test adds a real future migration and checks the public
symlink is unchanged on refusal. Signed DMG and full loopback promotion need
a disposable Machine.
