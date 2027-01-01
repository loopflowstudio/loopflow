CREATE INDEX work_local_completion ON work_local(completion_request)
WHERE completion_request IS NOT NULL;
