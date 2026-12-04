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

-- Rename the captured publishing skill while keeping its settings and
-- explicit step IDs, including inside XOR paths.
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

-- Captured skills and XOR routers carry their own prompt text. Rewrite
-- commands there without changing command arguments, step IDs or routing text.
WITH replacements(ordinal, old, new) AS (VALUES
    (1, 'Open the review page with `lf pr open`', 'Open the review page with `gh pr view --web`'),
    (2, 'lf pr publish', 'lf publish'),
    (3, 'lf pr open', 'lf publish'),
    (4, 'lf pr arm', 'lf land --no-wait'),
    (5, '`lf arm`', '`lf land --no-wait`'),
    (6, 'lf pr submit', 'lf submit'),
    (7, 'lf pr checks', 'gh pr checks'),
    (8, 'lf land --wait-and-fix', 'lf land')
)
UPDATE task_graphs
SET graph = (
    WITH RECURSIVE prompts(path, ordinal, content) AS (
        SELECT node.fullkey, 0, node.atom
        FROM json_tree(task_graphs.graph) AS node
        WHERE node.key = 'content' AND node.type = 'text'
          AND (node.path GLOB '*.Skill.skill' OR node.path GLOB '*.Xor.router')
          AND EXISTS (SELECT 1 FROM replacements WHERE instr(node.atom, old) > 0)
        UNION ALL
        SELECT prompt.path, replacement.ordinal,
               replace(prompt.content, replacement.old, replacement.new)
        FROM prompts AS prompt
        JOIN replacements AS replacement ON replacement.ordinal = prompt.ordinal + 1
    ), changes AS MATERIALIZED (
        SELECT row_number() OVER (ORDER BY path) AS ordinal, path, content
        FROM prompts
        WHERE ordinal = (SELECT max(ordinal) FROM replacements)
    ), rewritten(ordinal, graph) AS (
        SELECT 0, task_graphs.graph
        UNION ALL
        SELECT change.ordinal, json_set(rewritten.graph, change.path, change.content)
        FROM rewritten JOIN changes AS change ON change.ordinal = rewritten.ordinal + 1
    )
    SELECT graph FROM rewritten ORDER BY ordinal DESC LIMIT 1
)
WHERE instr(graph, 'lf pr ') > 0 OR instr(graph, '`lf arm`') > 0
   OR instr(graph, 'lf land --wait-and-fix') > 0;

CREATE TRIGGER task_graph_is_fixed BEFORE UPDATE OF graph ON task_graphs BEGIN
    SELECT RAISE(ABORT,'A Task Graph is fixed when taken up; take up another to replace it');
END;
