Upgrade Loopflow Desktop, the iPhone app, and `lf` together and restart
any Machine server still running an older build. Machine server protocol
revision 20 requires a `session` object on every transcript page, even
when `conversation` is null. Readers of `lf session transcript --json` can
use it for the Session's title, skill, and recorded end. The iPhone app
reloads old cached transcript pages from the live stream without dropping
drafts or unconfirmed steers.
