# Questions

## Assumptions taken (reversible)

- **SSH `--task` source uses the local resolver, not `addressed_work`.** The Task brief names `addressed_work` for all three sites. Plan review moved the third (`ssh.rs:151`) to `machine::task::resolve_task_id(&store, selector, None)` because the brief's version needed `addressed_work` to raise `NotFound` so `ssh.rs` could catch it and carry on. Behavior is the same either way; `TaskLookup` is deleted either way. To follow the brief literally, swap one call and add the `NotFound => None` arm.
