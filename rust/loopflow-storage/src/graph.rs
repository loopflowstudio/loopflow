use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CompiledGraph {
    pub name: String,
    pub steps: Vec<GraphNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GraphNode {
    pub key: u32,
    /// Authored occurrence id, when the definition names one.
    pub id: Option<String>,
    /// Literal skill name, operation, breakpoint, or XOR router.
    pub label: String,
    pub kind: GraphNodeKind,
    /// Key of the earlier node this deciding occurrence can return to.
    pub returns_to: Option<u32>,
    /// Composed Graphs this occurrence was compiled from, outermost first.
    pub sources: Vec<String>,
    /// XOR alternatives, sorted by name; empty for other kinds.
    pub paths: Vec<CompiledGraphPath>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GraphNodeKind {
    Breakpoint,
    Skill,
    Op,
    Xor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CompiledGraphPath {
    pub name: String,
    pub description: String,
    pub steps: Vec<GraphNode>,
}

/// Execution evidence for one backward edge in the pinned invocation. The edge
/// itself is the deciding node's `returns_to`; this carries only its counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GraphReturn {
    /// Key of the deciding occurrence that owns the edge.
    pub decider: u32,
    pub traversals: u32,
}

impl CompiledGraph {
    /// Look up a captured node, including nodes inside unselected alternatives.
    pub fn node_at(&self, id: u32) -> Option<&GraphNode> {
        fn find(nodes: &[GraphNode], id: u32) -> Option<&GraphNode> {
            nodes.iter().find_map(|node| {
                if node.key == id {
                    Some(node)
                } else {
                    node.paths.iter().find_map(|path| find(&path.steps, id))
                }
            })
        }
        find(&self.steps, id)
    }
}

/// The occurrence a step or breakpoint reached, including returns at each nesting level.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphPosition {
    pub key: u32,
    /// Return counts in authored order for each body from root to leaf.
    /// An empty level keeps the following counts aligned with their XOR path.
    pub iterations: Vec<Vec<u32>>,
}

/// Where a recorded step stands inside its compiled Graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionProjection {
    /// Key of the current occurrence; `None` once the Graph finished.
    pub current: Option<u32>,
    /// Occurrences already finished in the current pass, including the router of
    /// a selected XOR. Earlier passes' completions are not carried forward.
    pub completed: Vec<u32>,
    pub returns: Vec<GraphReturn>,
}

/// Project a recorded position onto its Graph. Deciders outside its path
/// report no traversals.
pub fn project_position(
    compiled: &CompiledGraph,
    position: &GraphPosition,
    finished: bool,
) -> PositionProjection {
    fn contains(node: &GraphNode, key: u32) -> bool {
        node.key == key
            || node
                .paths
                .iter()
                .any(|path| path.steps.iter().any(|node| contains(node, key)))
    }
    fn walk(
        nodes: &[GraphNode],
        key: u32,
        levels: &[Vec<u32>],
        active: bool,
        projection: &mut PositionProjection,
    ) {
        let counts = levels.first().filter(|_| active);
        let on_path = nodes.iter().position(|node| active && contains(node, key));
        let mut decider = 0;
        for (index, node) in nodes.iter().enumerate() {
            if on_path.is_some_and(|current| index < current) {
                projection.completed.push(node.key);
            }
            if node.returns_to.is_some() {
                projection.returns.push(GraphReturn {
                    decider: node.key,
                    traversals: counts
                        .and_then(|counts| counts.get(decider))
                        .copied()
                        .unwrap_or(0),
                });
                decider += 1;
            }
            let here = on_path == Some(index);
            if here && node.key == key {
                projection.current = Some(key);
            } else if here {
                projection.completed.push(node.key);
            }
            for path in &node.paths {
                let selected = here && path.steps.iter().any(|node| contains(node, key));
                walk(
                    &path.steps,
                    key,
                    levels.get(1..).unwrap_or_default(),
                    selected,
                    projection,
                );
            }
        }
    }
    let mut projection = PositionProjection {
        current: None,
        completed: Vec::new(),
        returns: Vec::new(),
    };
    walk(
        &compiled.steps,
        position.key,
        &position.iterations,
        true,
        &mut projection,
    );
    if finished {
        projection.current = None;
        projection.completed = compiled.steps.iter().map(|node| node.key).collect();
    }
    projection
}

pub fn loop_passes(iterations: &[Vec<u32>]) -> Option<String> {
    let loops: usize = iterations.iter().map(Vec::len).sum();
    let passes: Vec<String> = iterations
        .iter()
        .flatten()
        .enumerate()
        .filter(|(_, count)| **count > 0)
        .map(|(index, count)| {
            let pass = u64::from(*count) + 1;
            if loops == 1 {
                format!("pass {pass}")
            } else {
                format!("loop {} pass {pass}", index + 1)
            }
        })
        .collect();
    (!passes.is_empty()).then(|| passes.join(", "))
}

#[cfg(test)]
mod tests {
    use super::loop_passes;

    #[test]
    fn pass_labels_number_loops_across_nesting_levels() {
        assert_eq!(loop_passes(&[vec![], vec![2]]).as_deref(), Some("pass 3"));
        assert_eq!(
            loop_passes(&[vec![2, 0], vec![1]]).as_deref(),
            Some("loop 1 pass 3, loop 3 pass 2")
        );
        assert_eq!(loop_passes(&[vec![0, 0]]), None);
    }
}
