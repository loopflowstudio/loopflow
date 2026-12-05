Antigravity work sessions already running when you upgrade stay open. If you
want steers to wake an idle session, quit Antigravity and reopen the Session
with `lf resume`. Until then, steers arrive after a tool call or on the next
turn.

Work sessions now get their environment from the Machine server's interactive
login shell at startup. Move any exports that work sessions need out of the
terminal running `lf resume` and into the Machine's login shell startup files,
then restart the Machine server. Already-running providers keep their
environment.
