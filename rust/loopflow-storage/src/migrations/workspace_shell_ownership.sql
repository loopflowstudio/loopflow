-- An unbound Workspace has no Task to retire. Preserve every receipt and
-- keep the Task foreign key for shells launched from bound Workspaces.
CREATE TABLE workspace_shell_receipts (
    id TEXT PRIMARY KEY,
    task_id TEXT REFERENCES tasks(id),
    checkout TEXT NOT NULL,
    owner TEXT,
    created_at INTEGER NOT NULL,
    jobs_settled INTEGER NOT NULL DEFAULT 0,
    close_requested INTEGER NOT NULL DEFAULT 0,
    terminal_id TEXT REFERENCES held_terminals(id),
    launcher_lf_process_id TEXT
);
INSERT INTO workspace_shell_receipts
    SELECT id,task_id,checkout,owner,created_at,jobs_settled,close_requested,terminal_id,launcher_lf_process_id
    FROM desktop_shells;
DROP TABLE desktop_shells;
ALTER TABLE workspace_shell_receipts RENAME TO desktop_shells;
CREATE UNIQUE INDEX desktop_shells_owner ON desktop_shells(owner);
CREATE INDEX desktop_shells_task ON desktop_shells(task_id);
CREATE UNIQUE INDEX desktop_shells_terminal ON desktop_shells(terminal_id) WHERE terminal_id IS NOT NULL;
CREATE TRIGGER store_revision_desktop_shells_delete AFTER DELETE ON desktop_shells BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='processes';
END;
CREATE TRIGGER store_revision_desktop_shells_insert AFTER INSERT ON desktop_shells BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='processes';
END;
CREATE TRIGGER store_revision_desktop_shells_update AFTER UPDATE ON desktop_shells BEGIN
    UPDATE store_revisions SET revision=revision+1 WHERE domain='processes';
END;
