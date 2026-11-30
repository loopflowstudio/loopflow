# Questions (LOO-1134)

Assumptions made with nobody here; each is reversible.

- "Post merge checks" is read as the `macOS on main` workflow, the only red
  workflow on main at `8e7cc155c8`.
- The phone's two-Machine tests move to macOS in a new `LoopflowMobile`
  target, and the phone's request deadline goes from 15 s to Desktop's 60 s
  with no deadline on writes (concept review 1a, 2a, 3a). Alternatives are in
  the plan's Design.
- The native fixture uses Desktop's Unix control carrier. A short terminal
  fixture still redeems the phone's actual ticket and speaks the owner protocol
  over Unix, where the phone's WebSocket carrier cannot connect.
- The native Session test timed out waiting for recovery to open the prepared
  Session. The mini log also recorded "No agent selected" during checkout.
  Mini pins its Claude stand-in, and the test uses the phone's Start action
  when a Session needs a terminal.
