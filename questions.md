# Open questions (0bd99c)

- Retired → Reattach: hosted.rs sets Retired when cleanup closes the terminal
  ("Deliberate resume remains available"). Does Desktop's Reattach (fresh
  viewer via the Session attachment call) resume a retired Session, or does it
  fail with an unavailable reading? The assumption is that Reattach is the
  deliberate resume, so offering it is right. If attaching fails, the fresh
  viewer lands on `.unavailable`, which already offers Reattach. Verify during
  implement against the WorkDesktopTests fixture's `attachmentCalls`.
- Key name `close` vs `close_reason`: `close` mirrors the wire `Close { reason }`
  frame and stays short. Taken as `close`.
