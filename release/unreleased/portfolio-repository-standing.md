# Portfolio repository standing needs matching builds

Protocol revision 36 adds required `repositories` records to each Machine's
state (`lf machine state --json`), so Loopflow Desktop, Loopflow Mobile, the
CLI, and every registered Machine server must be updated together. Until an
earlier revision-36 Machine server is updated and restarted, its reading fails
to decode and Desktop shows every repository under **Nothing set aside**.
