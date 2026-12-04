# Process Topology Reference

OS lock serialization lives in [Delivery](delivery.md); process ownership lives in [Execution](execution.md); multi-Machine routing and installation live in [Machines](machines.md).

- Upgrade trade-off: an already-running `lf` across a first published→dev switch writes to its original store, whereas a dev→dev switch may fail against a newer schema; promotion does not discover every external shell or provider process.
