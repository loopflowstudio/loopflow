# Disk warnings need matching builds

Server protocol revision 29 adds `disk` to each Machine's state, so Loopflow
Desktop, Loopflow for iPhone, the CLI, and the server on every registered
Machine must be updated together. Restart any Machine server still running an
older build; until then clients report a version mismatch.
