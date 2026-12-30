-- Protocol 64 changes the serialized error. Only definite refusals were cached.
DELETE FROM command_answers WHERE error IS NOT NULL;
