# Clients, Servers & Execution Destinations

Machine routing (`lf --machine`), client access (`lf server`), installation (`lf install`), and Desktop presentation (`lf desktop`) have separate ownership.

- A Machine's identity, credentials, Work, and history survive server replacement; a paired phone is a client credential, not a Machine.
- If the server restarts mid-draft, Desktop keeps the screen, pauses input until the server acknowledges the same held terminal, and never replays unacknowledged input; **Retry** repairs connection only.
- Holders own PTYs and agents; Graph processes own Graphs; CLI mutations on a Machine can run without its server.
- Subscriptions carry complete readings and connection-local typed events; any gap or reconnect requires a fresh reading before resuming incremental updates.
