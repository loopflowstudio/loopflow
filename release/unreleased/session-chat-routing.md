Upgrade Loopflow Desktop, Loopflow for iPhone, and `lf` on every Machine
together. Run `lf install` locally and `lf machine update <name>` for each
added remote Machine (or `lf install --version <tag>` /
`lf install --revision <sha>` to match a remote Machine's build without
changing the recorded update stream). Machine server protocol revision 18
requires the Task field on transcript, Session steer, and steer delivery
requests. Restart any Machine server still running the old version and reopen
any review pages that were already open.
Unconfirmed iPhone steers saved before this upgrade still resend to the paired
Machine.
