use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::graph::transitions::{
    finish_step, GraphDecision, GraphProgress as TransitionProgress, GraphTransition, GraphVerdict,
};
use crate::graph::{ConcreteCommand, ConcreteSkill, ConcreteStep, ConcreteXor};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepProgress {
    pub index: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionContext {
    pub progress: Option<StepProgress>,
    pub direction: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ExecutionCursor {
    pub index: usize,
    /// The last successful step process, including a corrected provider turn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub producer: Option<loopflow_model::id::LfProcessId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child: Option<Box<NestedCursor>>,
    #[serde(default)]
    pub progress: TransitionProgress,
    #[serde(default)]
    pub iteration: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NestedCursor {
    Xor {
        selected: String,
        cursor: ExecutionCursor,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillOutcome {
    Completed,
    Waiting,
    /// Someone interrupted the Task; the Graph starts nothing further.
    Interrupted,
    Decided(GraphVerdict),
    Routed(String),
    Blocked(String),
    /// The Graph stops before this step, at this name: a person takes part
    /// there, or it merges and someone turned auto off.
    StopsAt(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphOutcome {
    Completed,
    Waiting,
    Interrupted,
    Blocked(String),
    /// The runner stopped before this step, where a person takes part or
    /// approves a merge; everything before it is complete.
    StoppedAt(String),
}

#[async_trait]
pub trait SkillExecutor: Send + Sync {
    /// Persist the complete root cursor before another boundary can execute.
    async fn checkpoint(&self, _cursor: &ExecutionCursor) -> Result<()> {
        Ok(())
    }

    /// Whether the run may apply the default move at this marker.
    fn continue_at_breakpoint(
        &self,
        stop: &crate::graph::Breakpoint,
        cursor: &ExecutionCursor,
    ) -> Result<bool>;

    async fn run_skill(
        &self,
        skill: &ConcreteSkill,
        ctx: ExecutionContext,
    ) -> Result<(SkillOutcome, Option<loopflow_model::id::LfProcessId>)>;

    async fn run_command(
        &self,
        ops: &ConcreteCommand,
        ctx: ExecutionContext,
    ) -> Result<(SkillOutcome, Option<loopflow_model::id::LfProcessId>)>;
}

#[derive(Debug, Clone)]
pub struct GraphRunner<E> {
    executor: E,
}

impl<E> GraphRunner<E> {
    pub fn new(executor: E) -> Self {
        Self { executor }
    }
}

impl<E: SkillExecutor> GraphRunner<E> {
    pub async fn run(&self, items: &[ConcreteStep], start_index: usize) -> Result<GraphOutcome> {
        let mut cursor = ExecutionCursor {
            index: start_index,
            ..ExecutionCursor::default()
        };
        self.run_with_cursor(items, &mut cursor).await
    }

    pub async fn run_with_cursor(
        &self,
        items: &[ConcreteStep],
        cursor: &mut ExecutionCursor,
    ) -> Result<GraphOutcome> {
        while cursor.index < items.len() {
            let outcome = self.tick(items, cursor).await?;
            self.executor.checkpoint(cursor).await?;
            if let Some(outcome) = outcome {
                return Ok(outcome);
            }
        }
        Ok(GraphOutcome::Completed)
    }

    pub async fn tick(
        &self,
        items: &[ConcreteStep],
        cursor: &mut ExecutionCursor,
    ) -> Result<Option<GraphOutcome>> {
        let (body, leaf) = cursor.current_body(items);
        let Some(item) = body.get(leaf.index) else {
            // Older saved interactive settlements can leave a completed child
            // waiting to return to its parent.
            return settle_step(items, cursor);
        };
        if !matches!(item, ConcreteStep::Breakpoint(_))
            && (leaf.progress.verdict.is_some() || leaf.route.is_some())
        {
            return settle_step(items, cursor);
        }
        let ctx = ExecutionContext {
            progress: cursor.child.is_none().then_some(StepProgress {
                index: cursor.index,
                total: items.len(),
            }),
            direction: leaf.progress.step_direction(),
        };
        let (outcome, process) = match item {
            ConcreteStep::Breakpoint(stop) => {
                return if self.executor.continue_at_breakpoint(stop, cursor)? {
                    settle_step(items, cursor)
                } else {
                    Ok(Some(GraphOutcome::StoppedAt(stop.name.clone())))
                };
            }
            ConcreteStep::Skill(skill) => self.executor.run_skill(skill, ctx).await?,
            ConcreteStep::Xor(branch) => {
                self.executor.run_skill(&branch.router_skill(), ctx).await?
            }
            ConcreteStep::Command(op) => self.executor.run_command(op, ctx).await?,
        };
        if matches!(
            outcome,
            SkillOutcome::Completed | SkillOutcome::Decided(_) | SkillOutcome::Routed(_)
        ) {
            cursor.producer = process;
        }
        match outcome {
            SkillOutcome::Completed => settle_step(items, cursor),
            SkillOutcome::Waiting => Ok(Some(GraphOutcome::Waiting)),
            SkillOutcome::Interrupted => Ok(Some(GraphOutcome::Interrupted)),
            SkillOutcome::Blocked(reason) => Ok(Some(GraphOutcome::Blocked(reason))),
            SkillOutcome::StopsAt(step) => Ok(Some(GraphOutcome::StoppedAt(step))),
            SkillOutcome::Decided(verdict) => {
                cursor.leaf_mut().progress.verdict = Some(verdict);
                Ok(None)
            }
            SkillOutcome::Routed(path) => {
                cursor.leaf_mut().route = Some(path);
                Ok(None)
            }
        }
    }
}

impl ConcreteXor {
    pub fn router_skill(&self) -> ConcreteSkill {
        ConcreteSkill {
            skill: self.router.clone(),
            id: None,
            interactive: false,
            interactive_name: None,
            returns: None,
            sources: self.sources.clone(),
        }
    }
}

impl ExecutionCursor {
    /// Resolve a parked review and carry the reply to the next worker or pass.
    pub fn continue_from_breakpoint(
        mut self,
        steps: &[ConcreteStep],
        decision: Option<GraphDecision>,
        reason: Option<&str>,
        reply: Option<&str>,
    ) -> Result<Self> {
        let (body, leaf) = self.current_body(steps);
        if !matches!(body.get(leaf.index), Some(ConcreteStep::Breakpoint(_))) {
            return Err(anyhow!("saved cursor is outside its breakpoint"));
        }
        if decision.is_some() && crate::graph::return_target(body, leaf.index).is_none() {
            return Err(anyhow!("this breakpoint has no loop decision"));
        }
        let verdict = &mut self.leaf_mut().progress.verdict;
        if let Some(decision) = decision {
            let summary = reason.or_else(|| verdict.as_ref().map(|saved| saved.summary.as_str()));
            if decision == GraphDecision::Iterate && summary.is_none() {
                return Err(anyhow!(
                    "iterating at this breakpoint requires `--reason <direction>`"
                ));
            }
            *verdict = Some(GraphVerdict {
                decision,
                summary: summary.unwrap_or("continue").to_owned(),
            });
        }
        // An iteration carries the reply through the whole pass. A reply
        // accompanying advance goes to the first step, even across an XOR exit.
        let mut handoff = reply;
        if let Some(iteration) = verdict
            .as_mut()
            .filter(|verdict| verdict.decision == GraphDecision::Iterate)
        {
            if let Some(reply) = handoff.take() {
                iteration.summary = reply.to_owned();
            }
        }
        self.finish(steps)?;
        if let Some(reply) = handoff {
            self.leaf_mut().progress.handoff = Some(reply.to_owned());
        }
        Ok(self)
    }

    pub fn leaf(&self) -> &Self {
        match self.child.as_deref() {
            Some(NestedCursor::Xor { cursor, .. }) => cursor.leaf(),
            None => self,
        }
    }

    pub fn leaf_mut(&mut self) -> &mut Self {
        match self.child {
            Some(ref mut child) => match child.as_mut() {
                NestedCursor::Xor { cursor, .. } => cursor.leaf_mut(),
            },
            None => self,
        }
    }

    /// Return no executable steps when the selection has no captured definition.
    pub fn current_body<'a>(&self, steps: &'a [ConcreteStep]) -> (&'a [ConcreteStep], &Self) {
        match self.child.as_deref() {
            Some(NestedCursor::Xor { selected, cursor }) => {
                match selected_body(steps, self.index, selected) {
                    Ok(body) => cursor.current_body(body),
                    Err(_) => (&[], cursor.leaf()),
                }
            }
            None => (steps, self),
        }
    }

    pub fn boundary_key(&self) -> String {
        let here = format!("{}:{}", self.index, self.iteration);
        match self.child.as_deref() {
            Some(NestedCursor::Xor {
                selected, cursor, ..
            }) => format!("{here}/{selected:?}/{}", cursor.boundary_key()),
            None => here,
        }
    }

    /// Settle one successful boundary, including a selected route or completed review.
    /// An error leaves the entire cursor unchanged.
    pub fn finish(&mut self, steps: &[ConcreteStep]) -> Result<bool> {
        let mut next = self.clone();
        let (body, leaf) = self.current_body(steps);
        if matches!(body.get(leaf.index), Some(ConcreteStep::Breakpoint(_))) {
            next.producer = None;
        }
        next.finish_inner(steps)?;
        let finished = next.index == steps.len();
        *self = next;
        Ok(finished)
    }

    fn finish_inner(&mut self, steps: &[ConcreteStep]) -> Result<()> {
        if let Some(NestedCursor::Xor { selected, cursor }) = self.child.as_deref_mut() {
            let body = selected_body(steps, self.index, selected)?;
            if cursor.index > body.len() {
                return Err(anyhow!(
                    "XOR child cursor exceeds captured path {selected:?}"
                ));
            }
            let iteration = cursor.iteration;
            if cursor.index < body.len() {
                cursor.finish_inner(body)?;
            }
            self.iteration = self
                .iteration
                .checked_add(cursor.iteration - iteration)
                .ok_or_else(|| anyhow!("Graph iteration overflow"))?;
            if cursor.index < body.len() {
                return Ok(());
            }
            let prefix = format!("xor:{}:{selected}/", self.index);
            for (key, count) in &cursor.progress.repeats {
                self.progress
                    .repeats
                    .insert(format!("{prefix}{key}"), *count);
            }
            self.progress.direction = cursor.progress.direction.clone();
            self.child = None;
        } else if let Some(ConcreteStep::Xor(branch)) = steps.get(self.index) {
            let selected = self
                .route
                .take()
                .ok_or_else(|| anyhow!("XOR requires a route selection"))?;
            let path = branch
                .paths
                .get(&selected)
                .ok_or_else(|| anyhow!("unknown XOR path {selected:?}"))?;
            self.progress.handoff = None;
            if !path.steps.is_empty() {
                let prefix = format!("xor:{}:{selected}/", self.index);
                let repeats = self
                    .progress
                    .repeats
                    .iter()
                    .filter_map(|(key, count)| {
                        key.strip_prefix(&prefix)
                            .map(|key| (key.to_owned(), *count))
                    })
                    .collect();
                self.child = Some(Box::new(NestedCursor::Xor {
                    selected,
                    cursor: Self {
                        progress: TransitionProgress {
                            direction: self.progress.direction.clone(),
                            handoff: None,
                            repeats,
                            verdict: None,
                        },
                        ..Self::default()
                    },
                }));
                return Ok(());
            }
        }
        if crate::graph::decision_edge(steps, self.index) == Some(self.index + 1) {
            anyhow::ensure!(
                self.progress.verdict.is_some(),
                "loop at step {} requires a decision",
                self.index
            );
            self.progress.handoff = None;
            self.index += 1;
            return Ok(());
        }
        match finish_step(steps, self.index, &mut self.progress)? {
            GraphTransition::Next(index) => self.index = index,
            GraphTransition::Repeat(index) => {
                self.iteration = self
                    .iteration
                    .checked_add(1)
                    .ok_or_else(|| anyhow!("Graph iteration overflow"))?;
                self.index = index;
            }
            GraphTransition::Finished => self.index = steps.len(),
            GraphTransition::Blocked(reason) => return Err(anyhow!(reason)),
        }
        Ok(())
    }
}

fn selected_body<'a>(
    steps: &'a [ConcreteStep],
    index: usize,
    selected: &str,
) -> Result<&'a [ConcreteStep]> {
    let Some(ConcreteStep::Xor(branch)) = steps.get(index) else {
        return Err(anyhow!(
            "XOR child cursor has no captured parent at index {index}"
        ));
    };
    branch
        .paths
        .get(selected)
        .map(|path| path.steps.as_slice())
        .ok_or_else(|| anyhow!("XOR child cursor has no captured path {selected:?}"))
}

fn settle_step(
    items: &[ConcreteStep],
    cursor: &mut ExecutionCursor,
) -> Result<Option<GraphOutcome>> {
    match cursor.finish(items) {
        Ok(_) => Ok(None),
        Err(error) => Ok(Some(GraphOutcome::Blocked(error.to_string()))),
    }
}

#[cfg(test)]
mod tests {
    use crate::graph::runner::{
        ExecutionContext, ExecutionCursor, GraphOutcome, GraphRunner, NestedCursor, SkillExecutor,
        SkillOutcome,
    };
    use crate::graph::transitions::{GraphDecision, GraphVerdict};
    use crate::graph::{
        Command, ConcreteCommand, ConcretePath, ConcreteSkill, ConcreteStep, ConcreteXor, Skill,
    };
    use anyhow::{anyhow, Result};
    use async_trait::async_trait;
    use std::collections::{BTreeMap, HashMap, VecDeque};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use tempfile::tempdir;

    fn current_skill(items: &[ConcreteStep], cursor: &ExecutionCursor) -> Option<ConcreteSkill> {
        let (items, cursor) = cursor.current_body(items);
        match items.get(cursor.index) {
            Some(ConcreteStep::Skill(skill)) => Some(skill.clone()),
            Some(ConcreteStep::Xor(branch)) => Some(branch.router_skill()),
            _ => None,
        }
    }

    #[derive(Debug, Clone)]
    struct RecordingExecutor {
        calls: Arc<Mutex<Vec<String>>>,
        verdicts: Arc<Mutex<Vec<String>>>,
        wait_on: Option<String>,
        outcomes: Arc<Mutex<HashMap<String, VecDeque<SkillOutcome>>>>,
        contexts: Arc<Mutex<Vec<(String, ExecutionContext)>>>,
        checkpoints: Arc<Mutex<Vec<ExecutionCursor>>>,
        stop_after_checkpoint: Option<usize>,
    }

    impl RecordingExecutor {
        fn new(_repo_root: PathBuf) -> Self {
            Self {
                calls: Arc::new(Mutex::new(Vec::new())),
                verdicts: Arc::new(Mutex::new(Vec::new())),
                wait_on: None,
                outcomes: Arc::new(Mutex::new(HashMap::new())),
                contexts: Arc::new(Mutex::new(Vec::new())),
                checkpoints: Arc::new(Mutex::new(Vec::new())),
                stop_after_checkpoint: None,
            }
        }

        fn with_verdicts(self, verdicts: &[&str]) -> Self {
            *self.verdicts.lock().expect("verdict mutex") =
                verdicts.iter().map(|value| value.to_string()).collect();
            self
        }

        fn with_wait(mut self, skill: &str) -> Self {
            self.wait_on = Some(skill.to_string());
            self
        }

        fn with_outcomes(self, name: &str, outcomes: Vec<SkillOutcome>) -> Self {
            self.outcomes
                .lock()
                .unwrap()
                .insert(name.to_owned(), outcomes.into());
            self
        }

        fn stop_after(mut self, count: usize) -> Self {
            self.stop_after_checkpoint = Some(count);
            self
        }

        fn saved_cursor(&self) -> ExecutionCursor {
            let saved = self.checkpoints.lock().unwrap().last().unwrap().clone();
            serde_json::from_value(serde_json::to_value(saved).unwrap()).unwrap()
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().expect("call mutex").clone()
        }
    }

    #[async_trait]
    impl SkillExecutor for RecordingExecutor {
        fn continue_at_breakpoint(
            &self,
            stop: &crate::graph::Breakpoint,
            _: &ExecutionCursor,
        ) -> Result<bool> {
            Ok(self.wait_on.as_deref() != Some(&stop.name))
        }

        async fn checkpoint(&self, cursor: &ExecutionCursor) -> Result<()> {
            let mut checkpoints = self.checkpoints.lock().unwrap();
            checkpoints.push(cursor.clone());
            if self.stop_after_checkpoint == Some(checkpoints.len()) {
                return Err(anyhow!("interrupted after checkpoint"));
            }
            Ok(())
        }

        async fn run_skill(
            &self,
            skill: &ConcreteSkill,
            ctx: ExecutionContext,
        ) -> Result<(SkillOutcome, Option<loopflow_model::id::LfProcessId>)> {
            self.calls
                .lock()
                .expect("call mutex")
                .push(skill.skill.name.clone());
            self.contexts
                .lock()
                .unwrap()
                .push((skill.skill.name.clone(), ctx));
            if let Some(outcome) = self
                .outcomes
                .lock()
                .unwrap()
                .get_mut(&skill.skill.name)
                .and_then(VecDeque::pop_front)
            {
                return Ok((outcome, None));
            }
            if skill.skill.name == "xor-route" {
                let mut routes = self.verdicts.lock().unwrap();
                return Ok((
                    routes
                        .first()
                        .cloned()
                        .map_or(SkillOutcome::Blocked("missing route".into()), |_| {
                            SkillOutcome::Routed(routes.remove(0))
                        }),
                    None,
                ));
            }
            if self.wait_on.as_deref() == Some(skill.skill.name.as_str()) {
                Ok((SkillOutcome::Waiting, None))
            } else {
                Ok((SkillOutcome::Completed, None))
            }
        }

        async fn run_command(
            &self,
            ops: &ConcreteCommand,
            ctx: ExecutionContext,
        ) -> Result<(SkillOutcome, Option<loopflow_model::id::LfProcessId>)> {
            let name = format!("op:{}", ops.item.display_name());
            self.contexts.lock().unwrap().push((name.clone(), ctx));
            self.calls.lock().unwrap().push(name);
            Ok((SkillOutcome::Completed, None))
        }
    }

    fn fixture_repo() -> std::io::Result<tempfile::TempDir> {
        let repo = tempdir()?;
        let skills = repo.path().join(".lf/skills");
        std::fs::create_dir_all(&skills)?;
        for name in [
            "work",
            "decide",
            "nested-work",
            "nested-review",
            "blocked-work",
            "selected-skill",
        ] {
            std::fs::write(
                skills.join(format!("{name}.md")),
                format!("Fixture skill {name}"),
            )?;
        }
        Ok(repo)
    }

    fn skill(name: &str) -> ConcreteSkill {
        ConcreteSkill {
            skill: Skill::named(name),
            id: None,
            interactive: false,
            interactive_name: None,
            returns: None,
            sources: vec!["test".to_string()],
        }
    }

    fn step(name: &str, returns: Option<usize>) -> ConcreteStep {
        let mut value = skill(name);
        value.id = Some(name.to_owned());
        value.returns = returns;
        ConcreteStep::Skill(value)
    }

    fn decision(decision: GraphDecision, summary: &str) -> SkillOutcome {
        SkillOutcome::Decided(GraphVerdict {
            decision,
            summary: summary.to_owned(),
        })
    }

    fn xor(graph: &str, repo: &Path) -> ConcreteStep {
        ConcreteStep::Xor(ConcreteXor {
            router: Skill::named("xor-route"),
            paths: BTreeMap::from([(
                "selected".to_owned(),
                ConcretePath {
                    steps: crate::graph::compile_graph(
                        &crate::graph::load_graph(graph, repo).unwrap(),
                        repo,
                    )
                    .unwrap(),
                    description: "selected path".to_owned(),
                },
            )]),
            sources: vec!["test".to_owned()],
        })
    }

    #[tokio::test]
    async fn a_breakpoint_keeps_the_selected_path_and_its_pending_verdict() {
        let repo = fixture_repo().unwrap();
        let graphs = repo.path().join(".lf/graphs");
        std::fs::create_dir_all(&graphs).unwrap();
        std::fs::write(graphs.join("choices.yaml"), "- xor:\n    paths:\n      selected:\n        description: Compare\n        steps:\n          - loop: [work, breakpoint]\n      other:\n        description: Skip\n        steps: [work, breakpoint]\n- breakpoint: finished\n").unwrap();
        let graph = crate::task_graph::CapturedGraph::load("choices", repo.path())
            .unwrap()
            .unwrap();
        let executor = RecordingExecutor::new(repo.path().into())
            .with_verdicts(&["selected"])
            .with_outcomes(
                "work",
                vec![decision(GraphDecision::Blocked, "Which layout?")],
            )
            .with_wait("after-work#2");
        let runner = GraphRunner::new(executor.clone());
        let mut cursor = ExecutionCursor::default();
        let parked = runner
            .run_with_cursor(&graph.steps, &mut cursor)
            .await
            .unwrap();
        assert_eq!(parked, GraphOutcome::StoppedAt("after-work#2".into()));
        let mut resumed = executor.saved_cursor();
        assert_eq!(
            resumed.finish(&graph.steps).unwrap_err().to_string(),
            "Which layout?"
        );
        assert_eq!(resumed, cursor);
        let verdict = resumed.leaf_mut().progress.verdict.as_mut().unwrap();
        verdict.decision = GraphDecision::Iterate;
        verdict.summary = "Use the compact layout".into();
        assert!(!resumed.finish(&graph.steps).unwrap());
        assert_eq!(resumed.leaf().progress.repeats["1"], 1);
        let bypass = RecordingExecutor::new(repo.path().into()).with_outcomes(
            "work",
            vec![decision(GraphDecision::Advance, "Comparison complete")],
        );
        assert_eq!(
            GraphRunner::new(bypass.clone())
                .run_with_cursor(&graph.steps, &mut resumed)
                .await
                .unwrap(),
            GraphOutcome::Completed
        );
        assert_eq!(bypass.calls(), ["work"]);
        assert_eq!(
            bypass.contexts.lock().unwrap()[0].1.direction.as_deref(),
            Some("Use the compact layout")
        );
        assert_eq!(executor.calls(), ["xor-route", "work"]);
        let mut jump = graph.find("after-work#2").unwrap().cursor();
        assert!(!jump.finish(&graph.steps).unwrap());
        assert_eq!(graph.step_name_of(&jump).as_deref(), Some("finished"));
    }

    #[tokio::test]
    async fn runner_runs_independent_loops_and_carries_direction_through_the_body() {
        let repo = fixture_repo().unwrap();
        let items = vec![
            step("init", None),
            step("a", None),
            step("compress", None),
            step("ra", Some(2)),
            step("middle", None),
            step("b", None),
            step("rb", Some(1)),
            step("final", None),
        ];
        let executor = RecordingExecutor::new(repo.path().to_owned())
            .with_outcomes(
                "ra",
                vec![
                    decision(GraphDecision::Iterate, "repair a"),
                    decision(GraphDecision::Advance, "a proven"),
                ],
            )
            .with_outcomes(
                "rb",
                vec![
                    decision(GraphDecision::Iterate, "repair b"),
                    decision(GraphDecision::Advance, "b proven"),
                ],
            );
        let mut cursor = ExecutionCursor::default();
        assert_eq!(
            GraphRunner::new(executor.clone())
                .run_with_cursor(&items, &mut cursor)
                .await
                .unwrap(),
            GraphOutcome::Completed
        );
        assert_eq!(
            executor.calls(),
            [
                "init", "a", "compress", "ra", "a", "compress", "ra", "middle", "b", "rb", "b",
                "rb", "final"
            ]
        );
        let contexts = executor.contexts.lock().unwrap();
        for index in [4, 5, 6] {
            assert_eq!(contexts[index].1.direction.as_deref(), Some("repair a"));
        }
        for index in [10, 11] {
            assert_eq!(contexts[index].1.direction.as_deref(), Some("repair b"));
        }
        for index in [0, 7, 8, 12] {
            assert_eq!(contexts[index].1.direction, None);
        }
        assert_eq!(
            cursor.progress.repeats,
            [("3".to_owned(), 1), ("6".to_owned(), 1)].into()
        );
        assert_eq!(cursor.iteration, 2);
        assert_eq!(cursor.index, items.len());
        assert_eq!(executor.saved_cursor(), cursor);
    }

    #[tokio::test]
    async fn a_step_that_stops_leaves_everything_before_it_done() {
        let repo = fixture_repo().unwrap();
        let items = vec![
            step("plan", None),
            step("design", None),
            step("build", None),
        ];
        let executor = RecordingExecutor::new(repo.path().to_owned());
        let outcome = GraphRunner::new(executor.clone())
            .run(&items, 0)
            .await
            .unwrap();
        assert_eq!(outcome, GraphOutcome::Completed);
        assert_eq!(executor.calls(), ["plan", "design", "build"]);
        // A step that stops the run (e.g. landing with auto off) leaves the cursor on it.
        let executor = RecordingExecutor::new(repo.path().to_owned())
            .with_outcomes("design", vec![SkillOutcome::StopsAt("design".into())]);
        let mut cursor = ExecutionCursor::default();
        let outcome = GraphRunner::new(executor.clone())
            .run_with_cursor(&items, &mut cursor)
            .await
            .unwrap();
        assert_eq!(outcome, GraphOutcome::StoppedAt("design".to_owned()));
        assert_eq!(cursor.index, 1);
    }

    #[tokio::test]
    async fn runner_keeps_iterating_until_advance() {
        let repo = fixture_repo().unwrap();
        let items = vec![
            step("work", None),
            step("decide", Some(1)),
            step("final", None),
        ];
        let outcomes = (0..20)
            .map(|_| decision(GraphDecision::Iterate, "useful work remains"))
            .chain([decision(GraphDecision::Advance, "work demonstrated")])
            .collect();
        let executor =
            RecordingExecutor::new(repo.path().to_owned()).with_outcomes("decide", outcomes);
        let mut cursor = ExecutionCursor::default();
        assert_eq!(
            GraphRunner::new(executor.clone())
                .run_with_cursor(&items, &mut cursor)
                .await
                .unwrap(),
            GraphOutcome::Completed
        );
        assert_eq!(
            executor
                .calls()
                .iter()
                .filter(|name| *name == "work")
                .count(),
            21
        );
        assert_eq!(
            executor
                .calls()
                .iter()
                .filter(|name| *name == "final")
                .count(),
            1
        );
        assert_eq!(cursor.progress.repeats["1"], 20);
        assert_eq!(cursor.index, items.len());
    }

    #[tokio::test]
    async fn overlapping_loops_revisit_work_until_their_decisions_advance() {
        let repo = fixture_repo().unwrap();
        let items = vec![
            step("start", None),
            step("middle", None),
            step("inner", Some(2)),
            step("outer", Some(2)),
            step("final", None),
        ];
        let executor = RecordingExecutor::new(repo.path().to_owned())
            .with_outcomes(
                "inner",
                vec![
                    decision(GraphDecision::Iterate, "first pass"),
                    decision(GraphDecision::Advance, "proven"),
                    decision(GraphDecision::Iterate, "try again"),
                    decision(GraphDecision::Advance, "revised work proven"),
                ],
            )
            .with_outcomes(
                "outer",
                vec![
                    decision(GraphDecision::Iterate, "overlapping pass"),
                    decision(GraphDecision::Advance, "whole work proven"),
                ],
            );
        let mut cursor = ExecutionCursor::default();
        assert_eq!(
            GraphRunner::new(executor.clone())
                .run_with_cursor(&items, &mut cursor)
                .await
                .unwrap(),
            GraphOutcome::Completed
        );
        assert_eq!(
            executor.calls(),
            [
                "start", "middle", "inner", "start", "middle", "inner", "outer", "middle", "inner",
                "start", "middle", "inner", "outer", "final"
            ]
        );
        assert_eq!(cursor.index, items.len());
        assert_eq!(
            cursor.progress.repeats,
            [("2".to_owned(), 2), ("3".to_owned(), 1)].into()
        );
        assert!(cursor.progress.verdict.is_none());
        assert_eq!(executor.saved_cursor(), cursor);
    }

    #[tokio::test]
    async fn missing_empty_and_blocked_decisions_never_run_final_steps() {
        let repo = fixture_repo().unwrap();
        let items = vec![
            step("work", None),
            step("decide", Some(1)),
            step("final", None),
        ];
        for outcome in [
            SkillOutcome::Completed,
            SkillOutcome::Blocked("need a policy".to_owned()),
            decision(GraphDecision::Advance, " "),
        ] {
            let executor = RecordingExecutor::new(repo.path().to_owned())
                .with_outcomes("decide", vec![outcome]);
            let mut cursor = ExecutionCursor::default();
            assert!(matches!(
                GraphRunner::new(executor.clone())
                    .run_with_cursor(&items, &mut cursor)
                    .await
                    .unwrap(),
                GraphOutcome::Blocked(_)
            ));
            assert_eq!(executor.calls(), ["work", "decide"]);
            assert_eq!(cursor.index, 1);
            assert_eq!(cursor.iteration, 0);
            assert!(cursor.progress.repeats.is_empty());
            assert_eq!(executor.saved_cursor(), cursor);
        }
    }

    #[tokio::test]
    async fn saved_decision_recovers_once_without_rerunning_the_deciding_skill() {
        let repo = fixture_repo().unwrap();
        let items = vec![
            step("work", None),
            step("decide", Some(1)),
            step("final", None),
        ];
        let executor = RecordingExecutor::new(repo.path().to_owned())
            .with_outcomes("decide", vec![decision(GraphDecision::Iterate, "repair")])
            .stop_after(2);
        assert!(GraphRunner::new(executor.clone())
            .run(&items, 0)
            .await
            .unwrap_err()
            .to_string()
            .contains("interrupted"));
        let mut cursor = executor.saved_cursor();
        assert_eq!(cursor.index, 1);
        assert!(cursor.progress.verdict.is_some());
        let resumed = RecordingExecutor::new(repo.path().to_owned())
            .with_outcomes("decide", vec![decision(GraphDecision::Advance, "proven")]);
        assert_eq!(
            GraphRunner::new(resumed.clone())
                .run_with_cursor(&items, &mut cursor)
                .await
                .unwrap(),
            GraphOutcome::Completed
        );
        assert_eq!(resumed.calls(), ["work", "decide", "final"]);
        assert_eq!(cursor.progress.repeats["1"], 1);
        assert!(cursor.progress.verdict.is_none());
        assert_eq!(
            GraphRunner::new(resumed.clone())
                .run_with_cursor(&items, &mut cursor)
                .await
                .unwrap(),
            GraphOutcome::Completed
        );
        assert_eq!(resumed.calls(), ["work", "decide", "final"]);
    }

    #[tokio::test]
    async fn nested_xor_checkpoints_root_and_recovers_a_pinned_pending_decision() {
        let repo = fixture_repo().unwrap();
        std::fs::create_dir_all(repo.path().join(".lf/graphs")).unwrap();
        std::fs::write(
            repo.path().join(".lf/graphs/outer.yaml"),
            "- xor:\n    paths:\n      selected:\n        graph: inner\n        description: selected path\n",
        )
        .unwrap();
        std::fs::write(
            repo.path().join(".lf/graphs/inner.yaml"),
            "- loop:\n    - work\n    - decide\n",
        )
        .unwrap();
        let items = vec![
            step("prefix", None),
            xor("outer", repo.path()),
            step("suffix", None),
        ];
        let executor = RecordingExecutor::new(repo.path().to_owned())
            .with_verdicts(&["selected", "selected"])
            .with_outcomes(
                "decide",
                vec![decision(GraphDecision::Iterate, "repair nested")],
            )
            .stop_after(7);
        assert!(GraphRunner::new(executor.clone())
            .run(&items, 0)
            .await
            .unwrap_err()
            .to_string()
            .contains("interrupted"));
        assert_eq!(
            executor.calls(),
            ["prefix", "xor-route", "xor-route", "work", "decide"]
        );
        let saved = executor.checkpoints.lock().unwrap().clone();
        assert_eq!(
            saved.iter().map(|cursor| cursor.index).collect::<Vec<_>>(),
            [1, 1, 1, 1, 1, 1, 1]
        );
        let NestedCursor::Xor { cursor: outer, .. } = saved[4].child.as_deref().unwrap();
        let NestedCursor::Xor { cursor: inner, .. } = outer.child.as_deref().unwrap();
        assert_eq!(inner.index, 0);
        let NestedCursor::Xor { cursor: outer, .. } = saved[5].child.as_deref().unwrap();
        let NestedCursor::Xor { cursor: inner, .. } = outer.child.as_deref().unwrap();
        assert_eq!(inner.index, 1);
        assert!(inner.progress.verdict.is_none());
        let mut cursor = executor.saved_cursor();
        let captured: Vec<ConcreteStep> =
            serde_json::from_value(serde_json::to_value(&items).unwrap()).unwrap();
        let mut legacy = serde_json::to_value(&cursor).unwrap();
        let mut child = &mut legacy["child"];
        for _ in 0..2 {
            assert!(child.get("steps").is_none());
            // Old cursor copies are redundant only because the parent definition
            // captures every path. Even a differing copy cannot replace it.
            child["steps"] = serde_json::to_value(vec![step("obsolete-copy", None)]).unwrap();
            child = &mut child["cursor"]["child"];
        }
        cursor = serde_json::from_value(legacy).unwrap();
        assert_eq!(cursor, executor.saved_cursor());
        assert_eq!(
            serde_json::to_value(&cursor).unwrap(),
            serde_json::to_value(executor.saved_cursor()).unwrap()
        );
        std::fs::remove_dir_all(repo.path().join(".lf")).unwrap();
        let items = captured;
        assert_eq!(current_skill(&items, &cursor).unwrap().skill.name, "decide");
        let resumed = RecordingExecutor::new(repo.path().to_owned())
            .with_outcomes("decide", vec![decision(GraphDecision::Advance, "proven")]);
        assert_eq!(
            GraphRunner::new(resumed.clone())
                .run_with_cursor(&items, &mut cursor)
                .await
                .unwrap(),
            GraphOutcome::Completed
        );
        assert_eq!(resumed.calls(), ["work", "decide", "suffix"]);
        let contexts = resumed.contexts.lock().unwrap();
        assert_eq!(contexts[0].1.direction.as_deref(), Some("repair nested"));
        assert_eq!(contexts[1].1.direction.as_deref(), Some("repair nested"));
        assert_eq!(contexts[2].1.direction, None);
        assert_eq!(cursor.index, 3);
        assert!(cursor.child.is_none());
    }

    #[tokio::test]
    async fn loop_direction_reaches_ops_and_xor_children() {
        let repo = fixture_repo().unwrap();
        std::fs::create_dir_all(repo.path().join(".lf/graphs")).unwrap();
        std::fs::write(
            repo.path().join(".lf/graphs/branch.yaml"),
            "- nested-work\n- nested-review\n",
        )
        .unwrap();
        let items = vec![
            step("work", None),
            ConcreteStep::Command(ConcreteCommand {
                item: Command {
                    command: "check".to_owned(),
                    args: vec![],
                },
                sources: vec![],
            }),
            xor("branch", repo.path()),
            step("decide", Some(3)),
            step("final", None),
        ];
        let executor = RecordingExecutor::new(repo.path().to_owned())
            .with_verdicts(&["selected", "selected"])
            .with_outcomes(
                "decide",
                vec![
                    decision(GraphDecision::Iterate, "revise all"),
                    decision(GraphDecision::Advance, "proven"),
                ],
            );
        assert_eq!(
            GraphRunner::new(executor.clone())
                .run(&items, 0)
                .await
                .unwrap(),
            GraphOutcome::Completed
        );
        assert_eq!(
            executor.calls(),
            [
                "work",
                "op:check",
                "xor-route",
                "nested-work",
                "nested-review",
                "decide",
                "work",
                "op:check",
                "xor-route",
                "nested-work",
                "nested-review",
                "decide",
                "final"
            ]
        );
        let contexts = executor.contexts.lock().unwrap();
        for index in 6..12 {
            assert_eq!(contexts[index].1.direction.as_deref(), Some("revise all"));
        }
        assert_eq!(contexts[12].1.direction, None);
    }

    #[tokio::test]
    async fn empty_xor_path_is_checkpointed_before_the_suffix_runs() {
        let repo = fixture_repo().unwrap();
        let items = vec![
            ConcreteStep::Xor(ConcreteXor {
                router: Skill::named("xor-route"),
                sources: vec![],
                paths: BTreeMap::from([(
                    "silence".to_owned(),
                    ConcretePath {
                        steps: vec![],
                        description: "nothing to do".to_owned(),
                    },
                )]),
            }),
            step("suffix", None),
        ];
        let executor = RecordingExecutor::new(repo.path().to_owned())
            .with_verdicts(&["silence"])
            .stop_after(1);
        assert!(GraphRunner::new(executor.clone())
            .run(&items, 0)
            .await
            .is_err());
        assert_eq!(executor.calls(), ["xor-route"]);
        let mut cursor = executor.saved_cursor();
        assert_eq!(cursor.route.as_deref(), Some("silence"));
        assert!(cursor.child.is_none());
        let resumed = RecordingExecutor::new(repo.path().to_owned());
        assert_eq!(
            GraphRunner::new(resumed.clone())
                .run_with_cursor(&items, &mut cursor)
                .await
                .unwrap(),
            GraphOutcome::Completed
        );
        assert_eq!(resumed.calls(), ["suffix"]);
    }

    #[tokio::test]
    async fn nested_blocker_retains_the_selected_path_and_stops_the_suffix() {
        let repo = fixture_repo().unwrap();
        std::fs::create_dir_all(repo.path().join(".lf/graphs")).unwrap();
        std::fs::write(
            repo.path().join(".lf/graphs/branch.yaml"),
            "- blocked-work\n",
        )
        .unwrap();
        let items = vec![xor("branch", repo.path()), step("suffix", None)];
        let executor = RecordingExecutor::new(repo.path().to_owned())
            .with_verdicts(&["selected"])
            .with_outcomes(
                "blocked-work",
                vec![SkillOutcome::Blocked("missing policy".to_owned())],
            );
        let mut cursor = ExecutionCursor::default();
        assert_eq!(
            GraphRunner::new(executor.clone())
                .run_with_cursor(&items, &mut cursor)
                .await
                .unwrap(),
            GraphOutcome::Blocked("missing policy".to_owned())
        );
        assert_eq!(executor.calls(), ["xor-route", "blocked-work"]);
        assert_eq!(cursor.index, 0);
        assert_eq!(
            current_skill(&items, &cursor).unwrap().skill.name,
            "blocked-work"
        );
        assert_eq!(executor.saved_cursor(), cursor);
    }

    #[tokio::test]
    async fn runner_runs_selected_xor_path() {
        let repo = fixture_repo().expect("tempdir");
        std::fs::create_dir_all(repo.path().join(".lf/graphs")).expect("graphs dir");
        std::fs::write(
            repo.path().join(".lf/graphs/branch.yaml"),
            "- selected-skill\n- cmd: next\n",
        )
        .expect("write graph");

        let executor = RecordingExecutor::new(repo.path().to_path_buf()).with_verdicts(&["ship"]);
        let runner = GraphRunner::new(executor.clone());
        let items = vec![ConcreteStep::Xor(ConcreteXor {
            router: Skill::named("xor-route"),
            paths: BTreeMap::from([(
                "ship".to_string(),
                ConcretePath {
                    steps: crate::graph::compile_graph(
                        &crate::graph::load_graph("branch", repo.path()).unwrap(),
                        repo.path(),
                    )
                    .unwrap(),
                    description: "ship it".to_string(),
                },
            )]),
            sources: vec!["test".to_string()],
        })];

        let outcome = runner.run(&items, 0).await.expect("runner run");
        assert_eq!(outcome, GraphOutcome::Completed);
        assert_eq!(
            executor.calls(),
            vec![
                "xor-route".to_string(),
                "selected-skill".to_string(),
                "op:next".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn runner_stops_when_executor_waits() {
        let repo = fixture_repo().expect("tempdir");
        let executor = RecordingExecutor::new(repo.path().to_path_buf()).with_wait("design");
        let runner = GraphRunner::new(executor.clone());
        let items = vec![
            ConcreteStep::Skill(skill("design")),
            ConcreteStep::Skill(skill("implement")),
        ];

        let outcome = runner.run(&items, 0).await.expect("runner run");
        assert_eq!(outcome, GraphOutcome::Waiting);
        assert_eq!(executor.calls(), vec!["design".to_string()]);
    }

    #[tokio::test]
    async fn runner_resumes_nested_xor_after_waiting_skill() {
        let repo = fixture_repo().expect("tempdir");
        std::fs::create_dir_all(repo.path().join(".lf/graphs")).expect("graphs dir");
        std::fs::write(
            repo.path().join(".lf/graphs/branch.yaml"),
            "- design\n- implement\n",
        )
        .expect("write graph");

        let items = vec![ConcreteStep::Xor(ConcreteXor {
            router: Skill::named("xor-route"),
            paths: BTreeMap::from([(
                "ship".to_string(),
                ConcretePath {
                    steps: crate::graph::compile_graph(
                        &crate::graph::load_graph("branch", repo.path()).unwrap(),
                        repo.path(),
                    )
                    .unwrap(),
                    description: "ship it".to_string(),
                },
            )]),
            sources: vec!["test".to_string()],
        })];

        let mut cursor = ExecutionCursor::default();
        let executor = RecordingExecutor::new(repo.path().to_path_buf())
            .with_verdicts(&["ship"])
            .with_wait("design");
        let outcome = GraphRunner::new(executor.clone())
            .run_with_cursor(&items, &mut cursor)
            .await
            .expect("runner run");
        assert_eq!(outcome, GraphOutcome::Waiting);
        assert_eq!(
            executor.calls(),
            vec!["xor-route".to_string(), "design".to_string()]
        );

        cursor = executor.saved_cursor();
        std::fs::remove_file(repo.path().join(".lf/graphs/branch.yaml")).unwrap();
        cursor.finish(&items).expect("advance cursor");
        let resumed = current_skill(&items, &cursor).expect("skill should remain");
        assert_eq!(resumed.skill.name, "implement");

        let executor = RecordingExecutor::new(repo.path().to_path_buf()).with_verdicts(&["ship"]);
        let outcome = GraphRunner::new(executor.clone())
            .run_with_cursor(&items, &mut cursor)
            .await
            .expect("resume runner");
        assert_eq!(outcome, GraphOutcome::Completed);
        assert_eq!(executor.calls(), vec!["implement".to_string()]);
    }

    #[tokio::test]
    async fn completed_saved_child_returns_without_replaying_work() {
        let body = vec![step("already-done", None)];
        let items = vec![
            ConcreteStep::Xor(ConcreteXor {
                router: Skill::named("xor-route"),
                paths: [(
                    "saved".into(),
                    ConcretePath {
                        description: "saved path".into(),
                        steps: body,
                    },
                )]
                .into(),
                sources: vec![],
            }),
            step("suffix", None),
        ];
        let mut cursor = ExecutionCursor {
            child: Some(Box::new(NestedCursor::Xor {
                selected: "saved".into(),
                cursor: ExecutionCursor {
                    index: 1,
                    ..Default::default()
                },
            })),
            ..Default::default()
        };
        let executor = RecordingExecutor::new(PathBuf::new());
        assert_eq!(
            GraphRunner::new(executor.clone())
                .run_with_cursor(&items, &mut cursor)
                .await
                .unwrap(),
            GraphOutcome::Completed
        );
        assert_eq!(executor.calls(), ["suffix"]);
        assert!(cursor.child.is_none());
    }

    #[tokio::test]
    async fn saved_xor_selection_requires_its_captured_parent_and_path() {
        let legacy = serde_json::json!({
            "index": 0,
            "child": {
                "type": "xor",
                "selected": "saved",
                "steps": [step("orphaned-copy", None)],
                "cursor": { "index": 0 }
            }
        });
        let saved: ExecutionCursor = serde_json::from_value(legacy).unwrap();
        let branch = |name: &str, steps| {
            ConcreteStep::Xor(ConcreteXor {
                router: Skill::named("xor-route"),
                paths: [(
                    name.into(),
                    ConcretePath {
                        description: name.into(),
                        steps,
                    },
                )]
                .into(),
                sources: vec![],
            })
        };
        for items in [
            vec![step("different-parent", None)],
            vec![branch("different-path", vec![step("wrong-work", None)])],
        ] {
            let mut cursor = saved.clone();
            assert!(current_skill(&items, &cursor).is_none());
            assert!(cursor
                .finish(&items)
                .unwrap_err()
                .to_string()
                .contains("captured"));
            let executor = RecordingExecutor::new(PathBuf::new());
            assert!(matches!(
                GraphRunner::new(executor.clone())
                    .run_with_cursor(&items, &mut cursor)
                    .await
                    .unwrap(),
                GraphOutcome::Blocked(_)
            ));
            assert!(executor.calls().is_empty());
            assert_eq!(cursor, saved);
        }
        let items = vec![branch("saved", vec![step("captured-work", None)])];
        let mut cursor = saved;
        cursor.leaf_mut().index = 2;
        let before = cursor.clone();
        assert!(current_skill(&items, &cursor).is_none());
        assert!(cursor
            .finish(&items)
            .unwrap_err()
            .to_string()
            .contains("exceeds"));
        assert_eq!(cursor, before);
    }

    #[tokio::test]
    async fn runner_runs_ops_items() {
        let repo = fixture_repo().expect("tempdir");
        let executor = RecordingExecutor::new(repo.path().to_path_buf());
        let runner = GraphRunner::new(executor.clone());
        let items = vec![ConcreteStep::Command(ConcreteCommand {
            item: Command {
                command: "sync".to_string(),
                args: vec!["--fast".to_string()],
            },
            sources: vec!["test".to_string()],
        })];

        let outcome = runner.run(&items, 0).await.expect("runner run");
        assert_eq!(outcome, GraphOutcome::Completed);
        assert_eq!(executor.calls(), vec!["op:sync --fast".to_string()]);
    }

    #[tokio::test]
    async fn breakpoint_handoff_reaches_immediate_next_step_only_while_iterate_carries_loop() {
        let repo = fixture_repo().expect("tempdir");
        let items = vec![
            step("kickoff", None),
            step("write-docs", None),
            step("implement", None),
            step("ship-review", None),
            ConcreteStep::Breakpoint(crate::graph::Breakpoint {
                name: "after-ship-review".into(),
                returns: Some(2),
                sources: vec![],
            }),
            step("deliver", None),
            step("verify", None),
        ];

        // 1. Non-loop handoff from after-explore reaches kickoff once and clears before write-docs/implement.
        let executor = RecordingExecutor::new(repo.path().to_path_buf())
            .with_wait("after-ship-review")
            .with_outcomes(
                "ship-review",
                vec![decision(GraphDecision::Advance, "looks good")],
            );
        let mut cursor = ExecutionCursor {
            index: 0,
            progress: crate::graph::transitions::GraphProgress {
                handoff: Some("1b — compact layout".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let outcome = GraphRunner::new(executor.clone())
            .run_with_cursor(&items, &mut cursor)
            .await
            .unwrap();
        assert_eq!(outcome, GraphOutcome::StoppedAt("after-ship-review".into()));
        let seen: Vec<_> = executor
            .contexts
            .lock()
            .unwrap()
            .iter()
            .map(|(name, ctx)| (name.clone(), ctx.direction.clone()))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("kickoff".into(), Some("1b — compact layout".into())),
                ("write-docs".into(), None),
                ("implement".into(), None),
                ("ship-review".into(), None),
            ]
        );

        // 2. Iterating at after-ship-review carries direction across every step of the repeated loop body
        //    (implement + ship-review), then advancing with a one-step handoff delivers it to deliver only,
        //    never leaking into verify.
        cursor.leaf_mut().progress.verdict = Some(GraphVerdict {
            decision: GraphDecision::Iterate,
            summary: "Fix the failing edge test".into(),
        });
        cursor.finish(&items).unwrap();
        let executor2 = RecordingExecutor::new(repo.path().to_path_buf())
            .with_wait("after-ship-review")
            .with_outcomes(
                "ship-review",
                vec![decision(GraphDecision::Advance, "fixed")],
            );
        let outcome = GraphRunner::new(executor2.clone())
            .run_with_cursor(&items, &mut cursor)
            .await
            .unwrap();
        assert_eq!(outcome, GraphOutcome::StoppedAt("after-ship-review".into()));
        let loop_seen: Vec<_> = executor2
            .contexts
            .lock()
            .unwrap()
            .iter()
            .map(|(name, ctx)| (name.clone(), ctx.direction.clone()))
            .collect();
        assert_eq!(
            loop_seen,
            vec![
                ("implement".into(), Some("Fix the failing edge test".into())),
                (
                    "ship-review".into(),
                    Some("Fix the failing edge test".into())
                ),
            ]
        );

        // Advance with a one-step reply: clears loop direction, reaches deliver once, not verify.
        cursor.finish(&items).unwrap();
        cursor.leaf_mut().progress.handoff = Some("Note the follow-up in PR".into());
        let executor3 = RecordingExecutor::new(repo.path().to_path_buf());
        let outcome = GraphRunner::new(executor3.clone())
            .run_with_cursor(&items, &mut cursor)
            .await
            .unwrap();
        assert_eq!(outcome, GraphOutcome::Completed);
        let post_seen: Vec<_> = executor3
            .contexts
            .lock()
            .unwrap()
            .iter()
            .map(|(name, ctx)| (name.clone(), ctx.direction.clone()))
            .collect();
        assert_eq!(
            post_seen,
            vec![
                ("deliver".into(), Some("Note the follow-up in PR".into())),
                ("verify".into(), None),
            ]
        );
    }
}
