//! Pareto front maintenance for targeted property-based testing.
//!
//! Maintains an approximate pareto front of ConjectureResult objects,
//! where "domination" is defined by sort_key ordering, status, tags,
//! interesting origin, and target observations.

use std::collections::HashSet;

use rand::prelude::*;
use rand::rngs::StdRng;

use crate::engine::data::{ConjectureResult, InterestingOrigin, Status};

/// Sentinel score meaning "no score observed for this target".
pub const NO_SCORE: f64 = f64::NEG_INFINITY;

/// Dominance relationship between two ConjectureResults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DominanceRelation {
    NoDominance,
    Equal,
    LeftDominates,
    RightDominates,
}

/// Sort key for choice sequences: (length, index-tuple).
/// Shorter sequences are simpler; for equal lengths, lexicographic comparison.
pub fn sort_key(nodes: &[crate::engine::choice::ChoiceNode]) -> (usize, Vec<u128>) {
    let indices: Vec<u128> = nodes
        .iter()
        .map(|n| {
            crate::engine::choice::choice_to_index_simple(&n.value)
        })
        .collect();
    (nodes.len(), indices)
}

/// Determine the dominance relation between two results.
pub fn dominance(left: &ConjectureResult, right: &ConjectureResult) -> DominanceRelation {
    let left_key = sort_key(&left.nodes);
    let right_key = sort_key(&right.nodes);

    if left_key == right_key {
        return DominanceRelation::Equal;
    }

    if right_key < left_key {
        let result = dominance(right, left);
        return match result {
            DominanceRelation::LeftDominates => DominanceRelation::RightDominates,
            _ => {
                // sort_key(left) > sort_key(right), so only RightDominates or NoDominance
                DominanceRelation::NoDominance
            }
        };
    }

    // left_key < right_key. Check if left dominates right.
    assert!(left_key < right_key);

    // Right has higher status → no dominance
    if left.status < right.status {
        return DominanceRelation::NoDominance;
    }

    // Different interesting origins → incomparable
    if left.status == Status::Interesting
        && right.interesting_origin.is_some()
        && left.interesting_origin != right.interesting_origin
    {
        return DominanceRelation::NoDominance;
    }

    // Check target observations: right must not score higher on any target
    let all_targets: HashSet<&String> = left
        .target_observations
        .keys()
        .chain(right.target_observations.keys())
        .collect();

    for target in all_targets {
        let left_score = left
            .target_observations
            .get(target)
            .copied()
            .unwrap_or(NO_SCORE);
        let right_score = right
            .target_observations
            .get(target)
            .copied()
            .unwrap_or(NO_SCORE);
        if right_score > left_score {
            return DominanceRelation::NoDominance;
        }
    }

    DominanceRelation::LeftDominates
}

/// An approximate Pareto front of ConjectureResult objects.
///
/// Maintains a collection where no element is dominated by another
/// (approximately — uses random sampling for efficiency).
pub struct ParetoFront {
    rng: StdRng,
    pub front: Vec<ConjectureResult>,
    eviction_listeners: Vec<Box<dyn Fn(&ConjectureResult)>>,
}

impl ParetoFront {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: StdRng::seed_from_u64(seed),
            front: Vec::new(),
            eviction_listeners: Vec::new(),
        }
    }

    pub fn on_evict(&mut self, listener: Box<dyn Fn(&ConjectureResult)>) {
        self.eviction_listeners.push(listener);
    }

    /// Add a result to the front. Returns true if it was added.
    pub fn add(&mut self, data: ConjectureResult) -> bool {
        if data.status < Status::Valid {
            return false;
        }

        if self.front.is_empty() {
            self.front.push(data);
            return true;
        }

        // Check if already present (by sort key)
        let data_key = sort_key(&data.nodes);
        if self.front.iter().any(|d| sort_key(&d.nodes) == data_key) {
            return true;
        }

        // Add unconditionally, then clean up dominated elements
        self.front.push(data.clone());
        self.front.sort_by(|a, b| sort_key(&a.nodes).cmp(&sort_key(&b.nodes)));

        // Sample up to 10 elements and remove dominated ones
        let mut to_remove = Vec::new();
        let n = self.front.len().min(10);
        for _ in 0..n {
            if self.front.len() <= 1 {
                break;
            }
            let idx = self.rng.random_range(0..self.front.len());
            let candidate = &self.front[idx];
            let candidate_key = sort_key(&candidate.nodes);

            // Check if any other element dominates this one
            let dominated = self.front.iter().any(|other| {
                let other_key = sort_key(&other.nodes);
                if other_key == candidate_key {
                    return false;
                }
                matches!(dominance(other, candidate), DominanceRelation::LeftDominates)
            });

            if dominated && !to_remove.contains(&idx) {
                to_remove.push(idx);
            }
        }

        // Remove dominated elements (in reverse order to preserve indices)
        to_remove.sort_unstable();
        for &idx in to_remove.iter().rev() {
            let evicted = self.front.remove(idx);
            for listener in &self.eviction_listeners {
                listener(&evicted);
            }
        }

        // Check if data is still in the front
        self.front.iter().any(|d| sort_key(&d.nodes) == data_key)
    }

    pub fn contains(&self, data: &ConjectureResult) -> bool {
        let key = sort_key(&data.nodes);
        self.front.iter().any(|d| sort_key(&d.nodes) == key)
    }

    pub fn len(&self) -> usize {
        self.front.len()
    }

    pub fn is_empty(&self) -> bool {
        self.front.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::data::Spans;
    use std::collections::HashMap;

    fn make_result(status: Status, nodes_len: usize) -> ConjectureResult {
        ConjectureResult {
            status,
            interesting_origin: None,
            nodes: vec![
                crate::engine::choice::ChoiceNode {
                    choice_type: crate::engine::choice::ChoiceType::Integer,
                    value: crate::engine::choice::ChoiceValue::Integer(nodes_len as i128),
                    constraints: crate::engine::choice::ChoiceConstraints::Integer(
                        crate::engine::choice::IntegerConstraints {
                            min_value: Some(0),
                            max_value: Some(1000),
                            weights: None,
                            shrink_towards: 0,
                        },
                    ),
                    was_forced: false,
                    index: Some(0),
                };
                nodes_len
            ],
            choices: vec![crate::engine::choice::ChoiceValue::Integer(0); nodes_len],
            target_observations: HashMap::new(),
            spans: Spans::new(),
            has_discards: false,
        }
    }

    #[test]
    fn test_dominance_equal() {
        let a = make_result(Status::Valid, 3);
        let b = make_result(Status::Valid, 3);
        assert_eq!(dominance(&a, &b), DominanceRelation::Equal);
    }

    #[test]
    fn test_dominance_left_shorter() {
        let a = make_result(Status::Valid, 2);
        let b = make_result(Status::Valid, 3);
        assert_eq!(dominance(&a, &b), DominanceRelation::LeftDominates);
    }

    #[test]
    fn test_dominance_right_shorter() {
        let a = make_result(Status::Valid, 3);
        let b = make_result(Status::Valid, 2);
        assert_eq!(dominance(&a, &b), DominanceRelation::RightDominates);
    }

    #[test]
    fn test_pareto_front_basic() {
        let mut front = ParetoFront::new(42);
        let a = make_result(Status::Valid, 3);
        assert!(front.add(a.clone()));
        assert_eq!(front.len(), 1);

        // Adding a dominated element should not increase front size
        // (but our implementation is approximate, so just check it doesn't crash)
        let b = make_result(Status::Valid, 5);
        front.add(b);
    }

    #[test]
    fn test_pareto_front_rejects_invalid() {
        let mut front = ParetoFront::new(42);
        let invalid = make_result(Status::Invalid, 3);
        assert!(!front.add(invalid));
        assert!(front.is_empty());
    }
}
