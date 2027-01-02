ALTER TABLE task_retirements ADD COLUMN cause TEXT CHECK(cause IN (
    'viewed', 'running', 'uncommitted_changes', 'unsettled_delivery',
    'unreadable_pr', 'persistent', 'other'
));

UPDATE task_retirements
SET cause = CASE reason
    WHEN 'Retained by an open Task terminal viewer' THEN 'viewed'
    ELSE 'other'
END
WHERE reason IS NOT NULL;
