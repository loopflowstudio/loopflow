# Update clients and servers together for protocol 64

Update Loopflow Desktop, Loopflow Mobile, the CLI, and connected Machine
servers together. Revision 64 requires an exact match. Older clients may
fail to decode the upgrade instruction.

Custom clients must read both `sentence` and `machine` on error frames.
These replace `message`. Either can be null, and at least one must be a
string. Display the guidance in `sentence` above the verbatim diagnostic
in `machine`. Detect expired transcript cursors by `data.reason` equal to
`cursor_expired`.

The automatic migration drops cached refusals and preserves successful
answers. Retrying a previously refused request with the same idempotency
key can run it again.
