### Review page titles require server revision 45

Upgrade Loopflow Desktop, Loopflow Mobile, the CLI and connected Machine servers
together. In `work.review`, decode `title` on every live and retained page.
Keep showing the filename when the value is `null`.

Review can list existing pages by title. Rebuild interactive pages with
`lf page build` so browser actions use the new protocol revision. Rebuilding
also fixes titles that show literal HTML entities.
