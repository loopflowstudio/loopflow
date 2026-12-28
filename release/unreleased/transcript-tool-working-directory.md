Update Loopflow Desktop, Loopflow Mobile, the CLI, and Machine servers together.
Protocol revision 52 requires an exact match. Each tool in `lf session transcript
--json` now includes `working_directory`, which is null when unknown.
