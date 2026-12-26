### Restart pre-existing Antigravity direct chats once after upgrading

Direct Antigravity chats (`lf -a agy`, `lf --work …`) now survive `lf install`
schema-floor upgrades by handing off to the installed `lf` on their next steer
wake. Chats started on an older build before this release do not carry that
hand-off; quit `agy` and reopen them once with `lf resume` so future
floor-raising updates hand off cleanly.
