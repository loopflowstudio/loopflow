-- leaving: github_people LOO-1225

-- Landing now waits by default. Drop `--wait-and-fix` from every captured
-- command's arguments, wherever it sits among them, and from the saved `land`
-- position named after those arguments (`command args…` joined by spaces),
-- without changing the Graph's topology or its run history. Skill prose spells
-- the flag with escaped quotes, so only argument elements match.
DROP TRIGGER task_graph_is_fixed;
UPDATE task_graphs
SET graph = replace(replace(replace(graph,
        '["--wait-and-fix"]', '[]'),
        '["--wait-and-fix",', '['),
        ',"--wait-and-fix"', ''),
    step = CASE WHEN step LIKE 'land %'
        THEN trim(replace(' ' || step || ' ', ' --wait-and-fix ', ' '))
        ELSE step END
WHERE instr(graph, '"--wait-and-fix"') > 0;
CREATE TRIGGER task_graph_is_fixed BEFORE UPDATE OF graph ON task_graphs BEGIN
    SELECT RAISE(ABORT,'A Task Graph is fixed when taken up; take up another to replace it');
END;
