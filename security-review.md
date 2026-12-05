# Work planning and filing identity

No new authority or credential path surfaced in the projection and filing changes.

- Peer Work reads still check the requested repository against the exact saved ID before reading a pane. Revision negotiation rejects an incompatible client before dispatching a Work read. The two UUID spellings have the same repository check.
- The planning query starts from the requested Work IDs, walks same-repository ancestors and reads active links. SQLite parameters carry selectors and tracker IDs. The Work mutation and Hub field validators still check name segments, link binding shape and HTTP(S) URLs. The read-only legacy file lookup checks relative path segments.
- Pins are read from the answering Machine for local and peer presentation. The Hub record still carries Work and WorkLink fields without pins, checkout paths or Sessions. Tracker creation uses the same existing credentials and UUID field on each provider.
- Tracker readback confirms a sent creation only on the repository, tracker and expected UUID. The two-store replay covers the canonical and released IDs and leaves a single row for each. A live provider test should exercise acceptance of the marked UUID and discovery by a second upgraded Machine.
