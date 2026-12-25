-- Binds a `work.attend` idempotency key in the transaction that changes the
-- Work, so a retry after a crash cannot undo a newer attend. Rows live 7 days.
CREATE TABLE work_attend_receipts (
    idempotency_key TEXT PRIMARY KEY,
    work_id TEXT NOT NULL,
    attended INTEGER NOT NULL CHECK (attended IN (0, 1)),
    recorded_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
