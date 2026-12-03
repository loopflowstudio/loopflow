-- leaving: github_people LOO-1225

-- Landing now waits by default. Rewrite `land` arguments, including steps
-- nested in XOR paths. The saved position uses the command and its arguments
-- joined by spaces. Leave every other command and the run history alone.
DROP TRIGGER task_graph_is_fixed;
UPDATE task_graphs
SET (graph, step) = (
    WITH RECURSIVE land_steps AS (
        SELECT row_number() OVER (ORDER BY node.fullkey) AS ordinal,
               node.fullkey || '.item.args' AS path,
               json_group_array(arg.value ORDER BY arg.key)
                   FILTER (WHERE arg.value <> '--wait-and-fix') AS args,
               'land' || group_concat(' ' || arg.value, '' ORDER BY arg.key) AS old_step,
               'land' || coalesce(group_concat(' ' || arg.value, '' ORDER BY arg.key)
                   FILTER (WHERE arg.value <> '--wait-and-fix'), '') AS new_step
        FROM json_tree(task_graphs.graph) AS node
        JOIN json_each(task_graphs.graph, node.fullkey || '.item.args') AS arg
        WHERE node.key = 'Command' AND node.type = 'object'
          AND task_graphs.graph ->> (node.fullkey || '.item.command') = 'land'
        GROUP BY node.fullkey
        HAVING count(*) FILTER (WHERE arg.value = '--wait-and-fix') > 0
    ), rewritten(ordinal, graph, step) AS (
        SELECT 0, task_graphs.graph, task_graphs.step
        UNION ALL
        SELECT land.ordinal, json_set(rewritten.graph, land.path, json(land.args)),
               CASE WHEN task_graphs.step = land.old_step THEN land.new_step ELSE rewritten.step END
        FROM rewritten JOIN land_steps AS land ON land.ordinal = rewritten.ordinal + 1
    )
    SELECT graph, step FROM rewritten ORDER BY ordinal DESC LIMIT 1
)
WHERE instr(graph, '"--wait-and-fix"') > 0;

-- Rename the captured publishing skill. Its prompt, settings and explicit
-- step IDs belong to the captured Graph, including inside XOR paths.
UPDATE task_graphs
SET (graph, step) = (
    WITH RECURSIVE skills AS (
        SELECT row_number() OVER (ORDER BY node.fullkey) AS ordinal,
               node.fullkey || CASE node.key
                   WHEN 'Skill' THEN '.skill.name'
                   ELSE '.router.name'
               END AS path,
               node.key = 'Xor' OR coalesce(node.value ->> 'interactive_name', node.value ->> 'id') IS NULL
                   AS uses_skill_name
        FROM json_tree(task_graphs.graph) AS node
        WHERE node.type = 'object'
          AND ((node.key = 'Skill' AND node.value ->> '$.skill.name' = 'pr-publish')
            OR (node.key = 'Xor' AND node.value ->> '$.router.name' = 'pr-publish'))
    ), rewritten(ordinal, graph, step) AS (
        SELECT 0, task_graphs.graph, task_graphs.step
        UNION ALL
        SELECT skill.ordinal, json_set(rewritten.graph, skill.path, 'review-and-publish'),
               CASE WHEN skill.uses_skill_name AND rewritten.step = 'pr-publish'
                    THEN 'review-and-publish' ELSE rewritten.step END
        FROM rewritten JOIN skills AS skill ON skill.ordinal = rewritten.ordinal + 1
    )
    SELECT graph, step FROM rewritten ORDER BY ordinal DESC LIMIT 1
)
WHERE instr(graph, '"pr-publish"') > 0;

CREATE TRIGGER task_graph_is_fixed BEFORE UPDATE OF graph ON task_graphs BEGIN
    SELECT RAISE(ABORT,'A Task Graph is fixed when taken up; take up another to replace it');
END;
