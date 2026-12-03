-- leaving: github_people LOO-1225

-- Landing now waits by default. Keep the captured step and its saved position
-- in agreement without changing the Graph's topology or its run history.
DROP TRIGGER task_graph_is_fixed;
UPDATE task_graphs
SET graph = replace(graph,
    '"Command":{"item":{"command":"land","args":["--wait-and-fix"]}',
    '"Command":{"item":{"command":"land","args":[]}'),
    step = CASE step WHEN 'land --wait-and-fix' THEN 'land' ELSE step END
WHERE instr(graph, '"Command":{"item":{"command":"land","args":["--wait-and-fix"]}') > 0;
CREATE TRIGGER task_graph_is_fixed BEFORE UPDATE OF graph ON task_graphs BEGIN
    SELECT RAISE(ABORT,'A Task Graph is fixed when taken up; take up another to replace it');
END;
