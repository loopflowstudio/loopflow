-- A file-backed Skill always has a source, even when it extends a builtin.
-- Freeze the shipped names here so retired definitions keep their only copy.
-- Rebuild the reference because builtin frontmatter is flattened into the Skill.
WITH RECURSIVE changes AS MATERIALIZED (
    SELECT runs.run_id, node.fullkey AS path,
           row_number() OVER (PARTITION BY runs.run_id ORDER BY node.id) AS ordinal,
           count(*) OVER (PARTITION BY runs.run_id) AS total,
           CASE WHEN node.value ->> 'occurrence' IS NULL
                THEN json_object('name', node.value ->> 'name')
                ELSE json_object('name', node.value ->> 'name',
                                 'occurrence', node.value -> 'occurrence')
           END AS reference
    FROM runs, json_tree(runs.graph) AS node
    WHERE runs.is_primary = 1 AND instr(runs.graph, '"content"') > 0
      AND node.type = 'object'
      AND (node.fullkey GLOB '*.Skill.skill' OR node.fullkey GLOB '*.Xor.router')
      AND node.value ->> 'source' IS NULL AND node.value ->> 'content' IS NOT NULL
      AND replace(node.value ->> 'name', '/', '-') IN (
          '5whys', 'advance', 'capture-tasks', 'ci-fix', 'commit-message', 'compress',
          'concept-review', 'debug', 'deep-clean', 'default', 'demo', 'design', 'explore',
          'implement', 'init', 'kickoff', 'launch-plan', 'loop-or-next', 'loopflow-validate',
          'measure', 'optimize-plan', 'polish', 'pr-message', 'prompt', 'qa', 'realign',
          'reduce', 'refine', 'reflect', 'release-notes', 'release-run', 'repo-operate',
          'repo-session', 'research', 'review-and-publish', 's1', 's2', 's3', 's4', 's5',
          'security-review', 'ship-decomposed', 'ship-review', 'split-wave', 'sync-conflicts',
          'task-operate', 'task-session', 'tech-review', 'token-compress', 'tour', 'triage',
          'unbreak', 'wave-operate', 'wave-session', 'write-docs', 'xor-route'
      )
), rewritten(run_id, ordinal, total, graph) AS (
    SELECT runs.run_id, 0, changes.total, runs.graph
    FROM changes JOIN runs ON runs.run_id = changes.run_id WHERE changes.ordinal = 1
    UNION ALL
    SELECT r.run_id, c.ordinal, c.total, json_set(r.graph, c.path, json(c.reference))
    FROM rewritten AS r JOIN changes AS c ON c.run_id = r.run_id AND c.ordinal = r.ordinal + 1
)
UPDATE runs SET graph = rewritten.graph
FROM rewritten WHERE runs.run_id = rewritten.run_id AND rewritten.ordinal = rewritten.total;
