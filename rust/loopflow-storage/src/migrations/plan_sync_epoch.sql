-- The planning epoch is the protocol version of the stored plan rows.
-- When raising it, translate or reset plan_carriers.seen_seq,
-- plan_outgoing.page, and plan_received in the same migration that updates
-- plan_epoch. No cursor, staged page, or receipt carries its own epoch.
CREATE TABLE plan_epoch (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    protocol_version INTEGER NOT NULL CHECK(protocol_version > 0)
);

-- unify_work_tree already translated the v1 sequences and cleared old pages.
INSERT INTO plan_epoch(singleton, protocol_version) VALUES (1, 2);
