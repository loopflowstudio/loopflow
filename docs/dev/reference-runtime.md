# Runtime Reference

Graph execution lives in [Planning](planning.md), harness launch in [Execution](execution.md), and Task delivery in [Delivery](delivery.md).

- Steer delivery proves local stdout emission only, never model compliance; elapsed time never authorizes retrying a prepared steer without proving its emitter exited.
- Recovery after `AgentProcess` exit does not preserve unsubmitted terminal editor text.
