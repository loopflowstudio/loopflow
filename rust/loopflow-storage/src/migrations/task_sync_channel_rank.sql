DROP INDEX idx_tasks_sync_channel;
CREATE INDEX tasks_sync_channel_rank ON tasks(sync_channel, planning_rank);
