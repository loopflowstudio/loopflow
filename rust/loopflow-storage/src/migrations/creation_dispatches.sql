CREATE TABLE creation_dispatches (
    request_id TEXT PRIMARY KEY NOT NULL,
    fingerprint TEXT NOT NULL,
    destination_machine_id TEXT NOT NULL,
    repository_id TEXT NOT NULL,
    task_id TEXT NOT NULL
);
