# Update clients and servers together for protocol 76

Update the CLI, Loopflow Desktop, Loopflow Mobile and all connected Machine
servers together. The handshake requires revision 76 on both sides.

Include `reason` in every `run.answer` request. Send text to save a checkpoint
reply and pass it to the next step, or `null` to continue without a message.
