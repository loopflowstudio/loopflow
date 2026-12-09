//! Assign ports and channels before the browser measures node boxes.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{bail, Result};
use serde::Serialize;

use super::{DiffState, Direction, Edge, Tier};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Position {
    tier: usize,
    column: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

const GUTTERS: [Side; 2] = [Side::Left, Side::Right];

#[derive(Debug, Serialize)]
struct Port<'a> {
    node: &'a str,
    side: Side,
    index: usize,
    count: usize,
}

impl<'a> Port<'a> {
    fn new(node: &'a str, side: Side) -> Self {
        Self {
            node,
            side,
            index: 0,
            count: 1,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Route {
    Same,
    Adjacent { track: usize, tracks: usize },
    Skip { side: Side, lane: usize },
}

#[derive(Debug, Serialize)]
pub(super) struct Wire<'a> {
    start: Port<'a>,
    end: Port<'a>,
    #[serde(flatten)]
    route: Route,
    start_arrow: bool,
    end_arrow: bool,
    dashed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff: Option<DiffState>,
}

pub(super) fn wires<'a>(tiers: &[Tier<'_>], edges: &'a [Edge]) -> Result<Vec<Wire<'a>>> {
    let positions: HashMap<_, _> = tiers
        .iter()
        .enumerate()
        .flat_map(|(tier, row)| {
            row.keys
                .iter()
                .enumerate()
                .map(move |(column, key)| (*key, Position { tier, column }))
        })
        .collect();
    let mut wires = Vec::with_capacity(edges.len());
    let mut rows: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut skips = Vec::new();

    for (index, edge) in edges.iter().enumerate() {
        let (mut start, mut end) = (edge.from.as_str(), edge.to.as_str());
        let reversed = positions[start] > positions[end];
        if reversed {
            std::mem::swap(&mut start, &mut end);
        }
        let (a, b) = (positions[start], positions[end]);
        let (start_side, end_side, route) = match b.tier - a.tier {
            0 => {
                if b.column - a.column != 1 {
                    let blocker = tiers[a.tier].keys[a.column + 1];
                    bail!(
                        "line {}: <lf-edge> {} → {} is blocked by {blocker:?} in tier {}",
                        edge.line,
                        edge.from,
                        edge.to,
                        a.tier + 1
                    );
                }
                (Side::Right, Side::Left, Route::Same)
            }
            1 => {
                rows.entry(a.tier).or_default().push(index);
                (
                    Side::Bottom,
                    Side::Top,
                    Route::Adjacent {
                        track: 0,
                        tracks: 1,
                    },
                )
            }
            _ => {
                let left = a.column == 0 && b.column == 0;
                let right = a.column + 1 == tiers[a.tier].keys.len()
                    && b.column + 1 == tiers[b.tier].keys.len();
                if !left && !right {
                    bail!(
                        "line {}: <lf-edge> {} → {} must share a left or right outer column",
                        edge.line,
                        edge.from,
                        edge.to
                    );
                }
                skips.push(Skip {
                    index,
                    start: a.tier,
                    end: b.tier,
                    sides: [left, right],
                });
                // The gutter solver fills these ports and the lane.
                (
                    Side::Left,
                    Side::Left,
                    Route::Skip {
                        side: Side::Left,
                        lane: 0,
                    },
                )
            }
        };
        let both = matches!(edge.direction, Direction::Both);
        let forward = matches!(edge.direction, Direction::Forward);
        wires.push(Wire {
            start: Port::new(start, start_side),
            end: Port::new(end, end_side),
            route,
            start_arrow: both || (forward && reversed),
            end_arrow: both || (forward && !reversed),
            dashed: edge.dashed,
            diff: edge.diff,
        });
    }

    for (tier, row) in &mut rows {
        let columns = |index: usize| {
            let wire = &wires[index];
            (
                positions[wire.start.node].column,
                positions[wire.end.node].column,
            )
        };
        row.sort_unstable_by_key(|&index| columns(index));
        for pair in row.windows(2) {
            let (_, left_end) = columns(pair[0]);
            let (_, right_end) = columns(pair[1]);
            if left_end > right_end {
                let (left, right) = (&wires[pair[0]], &wires[pair[1]]);
                bail!(
                    "<lf-edge> {} crosses {}. Reorder tier {} (e.g. swap {:?} and {:?})",
                    edges[pair[0]].description(),
                    edges[pair[1]].description(),
                    tier + 2,
                    left.end.node,
                    right.end.node,
                );
            }
        }
    }

    assign_gutters(tiers, edges, &mut skips, &mut wires)?;
    assign_ports(&positions, &mut wires);
    for row in rows.values() {
        // With ordered endpoints, overlapping horizontal runs point the same
        // way. Route rightward runs from right to left and leftward runs from
        // left to right, so their vertical legs stay clear of earlier tracks.
        let (rightward, leftward): (Vec<_>, Vec<_>) = row.iter().copied().partition(|&index| {
            let wire = &wires[index];
            let (start, end) = (&wire.start, &wire.end);
            let a = positions[start.node].column;
            let b = positions[end.node].column;
            (a, (start.index + 1) * (end.count + 1)) <= (b, (end.index + 1) * (start.count + 1))
        });
        for (track, index) in rightward.into_iter().rev().chain(leftward).enumerate() {
            wires[index].route = Route::Adjacent {
                track,
                tracks: row.len(),
            };
        }
    }

    Ok(wires)
}

fn assign_ports(positions: &HashMap<&str, Position>, wires: &mut [Wire<'_>]) {
    let mut ports = BTreeMap::<_, Vec<_>>::new();
    for (index, wire) in wires.iter().enumerate() {
        for (start, port, other) in [
            (true, &wire.start, &wire.end),
            (false, &wire.end, &wire.start),
        ] {
            let position = positions[other.node];
            // On a gutter side, arrivals sit above departures. For edges
            // sharing a node, the outer interval then encloses the inner one.
            let order = match port.side {
                Side::Left | Side::Right => (usize::from(start), usize::MAX - position.tier),
                Side::Top | Side::Bottom => (0, position.column),
            };
            ports
                .entry((port.node, port.side))
                .or_default()
                .push((order, index, start));
        }
    }
    for entries in ports.values_mut() {
        entries.sort_unstable();
        let count = entries.len();
        for (port_index, (_, index, start)) in entries.iter().copied().enumerate() {
            let wire = &mut wires[index];
            let port = if start {
                &mut wire.start
            } else {
                &mut wire.end
            };
            port.index = port_index;
            port.count = count;
        }
    }
}

struct Skip {
    index: usize,
    start: usize,
    end: usize,
    sides: [bool; 2],
}

type Lanes = [[Option<usize>; 2]; 2];

fn assign_gutters(
    tiers: &[Tier<'_>],
    edges: &[Edge],
    skips: &mut [Skip],
    wires: &mut [Wire<'_>],
) -> Result<()> {
    skips.sort_unstable_by_key(|skip| (skip.start, Reverse(skip.end), skip.index));
    let mut rejected = HashSet::new();
    let mut placements = Vec::with_capacity(skips.len());
    let mut failure = (0, [[None; 2]; 2]);
    if !place_skip(
        skips,
        [[None; 2]; 2],
        &mut placements,
        &mut rejected,
        &mut failure,
    ) {
        let (index, active) = failure;
        let skip = &skips[index];
        let edge = &edges[skip.index];
        let blockers: Vec<_> = active
            .iter()
            .zip(skip.sides)
            .filter(|(_, allowed)| *allowed)
            .flat_map(|(lanes, _)| lanes.iter().flatten())
            .map(|&other| edges[skips[other].index].description())
            .collect();
        bail!(
            "<lf-edge> {} cannot fit in two non-interleaving gutter lanes per side. Conflicts with {}",
            edge.description(), blockers.join(", "),
        );
    }

    for (skip, (side, lane)) in skips.iter().zip(placements) {
        let wire = &mut wires[skip.index];
        wire.start.side = side;
        wire.end.side = side;
        wire.route = Route::Skip { side, lane };
    }
    Ok(())
}

fn place_skip(
    skips: &[Skip],
    mut active: Lanes,
    placements: &mut Vec<(Side, usize)>,
    rejected: &mut HashSet<(usize, Lanes)>,
    failure: &mut (usize, Lanes),
) -> bool {
    let index = placements.len();
    let Some(skip) = skips.get(index) else {
        return true;
    };
    for lane in active.iter_mut().flatten() {
        if lane.is_some_and(|other| skips[other].end <= skip.start) {
            *lane = None;
        }
    }
    // Only the four occupied lanes can restrict later edges. Memoize those
    // states so flexible single-node tiers do not cause unbounded backtracking.
    if !rejected.insert((index, active)) {
        return false;
    }
    if index >= failure.0 {
        *failure = (index, active);
    }
    for (side, lanes) in active.iter().enumerate() {
        if !skip.sides[side]
            || lanes[0].is_some()
            || lanes[1].is_some_and(|outer| skips[outer].end < skip.end)
        {
            continue;
        }
        // A nested edge must take the inner lane. An empty gutter may need
        // the outer lane to make room for an as-yet unseen nested edge.
        for lane in 0..2 {
            if lanes[lane].is_some() {
                continue;
            }
            let mut next = active;
            next[side][lane] = Some(index);
            placements.push((GUTTERS[side], lane));
            if place_skip(skips, next, placements, rejected, failure) {
                return true;
            }
            placements.pop();
        }
    }
    false
}
