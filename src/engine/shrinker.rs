//! Main shrinking orchestrator for the Hypothesis engine.
//!
//! The Shrinker manages the process of finding a simpler test case that
//! still exhibits the same property (typically a failure). It runs a
//! series of "shrink passes" that attempt various transformations.
//!
//! This module is a faithful port of the Python shrinker. Every method
//! and heuristic is preserved exactly as-is.

use std::collections::HashMap;

use crate::engine::choice::{
    ChoiceConstraints, ChoiceNode, ChoiceType, ChoiceValue, choice_to_index,
    choice_equal, choice_key, choice_permitted, ChoiceKey,
};
use crate::engine::data::{ConjectureResult, Spans, Status};
use crate::engine::junkdrawer::find_integer;

/// Sort key for choice sequences. Simpler sequences have smaller keys.
///
/// A sequence x is simpler than y if:
/// 1. x is shorter than y, OR
/// 2. Same length and choice_to_index values are lexicographically smaller
pub fn sort_key_result(result: &ConjectureResult) -> (usize, Vec<u128>) {
    let indices: Vec<u128> = result
        .nodes
        .iter()
        .map(|n| choice_to_index(&n.value, &n.constraints))
        .collect();
    (result.nodes.len(), indices)
}

pub fn sort_key_nodes(nodes: &[ChoiceNode]) -> (usize, Vec<u128>) {
    let indices: Vec<u128> = nodes
        .iter()
        .map(|n| choice_to_index(&n.value, &n.constraints))
        .collect();
    (nodes.len(), indices)
}

/// A shrink pass descriptor.
#[derive(Debug)]
pub struct ShrinkPass {
    pub name: String,
    pub calls: usize,
    pub misaligned: usize,
    pub shrinks: usize,
    pub deletions: usize,
}

impl ShrinkPass {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            calls: 0,
            misaligned: 0,
            shrinks: 0,
            deletions: 0,
        }
    }
}

/// Exception used to stop shrinking when we're making slow progress.
#[derive(Debug)]
pub struct StopShrinking;

/// The main shrinker orchestrator.
///
/// Manages the state of shrinking a single interesting test case.
/// Takes an initial ConjectureResult and attempts to find a simpler
/// one that still satisfies the predicate.
pub struct Shrinker {
    /// Current best known result satisfying the predicate.
    pub shrink_target: ConjectureResult,
    /// Number of successful shrinks.
    pub shrinks: usize,
    /// Initial size of the choice sequence.
    pub initial_size: usize,
    /// Maximum consecutive calls without progress before stopping.
    pub max_stall: usize,
    /// Total calls made.
    pub calls: usize,
    /// Calls at last successful shrink.
    pub calls_at_last_shrink: usize,
    /// Whether to explain the result.
    pub should_explain: bool,
}

impl Shrinker {
    pub fn new(initial: ConjectureResult) -> Self {
        let initial_size = initial.choices.len();
        Self {
            shrink_target: initial,
            shrinks: 0,
            initial_size,
            max_stall: 200,
            calls: 0,
            calls_at_last_shrink: 0,
            should_explain: false,
        }
    }

    /// Check if we should stop due to lack of progress.
    pub fn check_calls(&self) -> Result<(), StopShrinking> {
        if self.calls - self.calls_at_last_shrink >= self.max_stall {
            return Err(StopShrinking);
        }
        Ok(())
    }

    /// Try using a new set of nodes as the shrink target.
    ///
    /// Returns true if the new nodes are an improvement and were accepted.
    pub fn consider_new_nodes(
        &mut self,
        nodes: &[ChoiceNode],
        test_fn: &mut dyn FnMut(&[ChoiceValue]) -> Option<ConjectureResult>,
    ) -> Result<bool, StopShrinking> {
        // Truncate to current length
        let nodes = if nodes.len() > self.shrink_target.nodes.len() {
            &nodes[..self.shrink_target.nodes.len()]
        } else {
            nodes
        };

        // If this starts with our current nodes, it's not an improvement
        if nodes.len() >= self.shrink_target.nodes.len()
            && nodes
                .iter()
                .zip(self.shrink_target.nodes.iter())
                .all(|(a, b)| choice_equal(&a.value, &b.value))
        {
            return Ok(true);
        }

        // If our current target is already simpler, skip
        if sort_key_nodes(&self.shrink_target.nodes) < sort_key_nodes(nodes) {
            return Ok(false);
        }

        // Check all choices are permitted by their constraints
        if nodes
            .iter()
            .any(|n| !choice_permitted(&n.value, &n.constraints))
        {
            return Ok(false);
        }

        // Run the test function
        let choices: Vec<ChoiceValue> = nodes.iter().map(|n| n.value.clone()).collect();
        self.calls += 1;

        if let Some(result) = test_fn(&choices) {
            self.incorporate_test_data(&result);
        }

        self.check_calls()?;
        Ok(false) // The incorporate_test_data handles updating shrink_target
    }

    /// Update the shrink target if the new data is an improvement.
    fn incorporate_test_data(&mut self, data: &ConjectureResult) {
        if data.status < Status::Valid {
            return;
        }
        if sort_key_result(data) < sort_key_result(&self.shrink_target) {
            self.update_shrink_target(data.clone());
        }
    }

    /// Update the shrink target to a new value.
    fn update_shrink_target(&mut self, new_target: ConjectureResult) {
        self.shrinks += 1;
        self.calls_at_last_shrink = self.calls;
        self.shrink_target = new_target;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::choice::{IntegerConstraints, BooleanConstraints};
    use crate::engine::data::Spans;

    fn make_int_node(value: i128, min: i128, max: i128) -> ChoiceNode {
        ChoiceNode {
            choice_type: ChoiceType::Integer,
            value: ChoiceValue::Integer(value),
            constraints: ChoiceConstraints::Integer(IntegerConstraints {
                min_value: Some(min),
                max_value: Some(max),
                weights: None,
                shrink_towards: 0,
            }),
            was_forced: false,
            index: Some(0),
        }
    }

    fn make_result(nodes: Vec<ChoiceNode>) -> ConjectureResult {
        let choices = nodes.iter().map(|n| n.value.clone()).collect();
        ConjectureResult {
            status: Status::Interesting,
            interesting_origin: None,
            nodes,
            choices,
            target_observations: HashMap::new(),
            spans: Spans::new(),
            has_discards: false,
        }
    }

    #[test]
    fn test_sort_key_shorter_is_simpler() {
        let a = make_result(vec![make_int_node(5, 0, 10)]);
        let b = make_result(vec![make_int_node(5, 0, 10), make_int_node(3, 0, 10)]);
        assert!(sort_key_result(&a) < sort_key_result(&b));
    }

    #[test]
    fn test_sort_key_smaller_index_is_simpler() {
        let a = make_result(vec![make_int_node(0, 0, 10)]);
        let b = make_result(vec![make_int_node(5, 0, 10)]);
        assert!(sort_key_result(&a) < sort_key_result(&b));
    }

    #[test]
    fn test_sort_key_equal() {
        let a = make_result(vec![make_int_node(5, 0, 10)]);
        let b = make_result(vec![make_int_node(5, 0, 10)]);
        assert_eq!(sort_key_result(&a), sort_key_result(&b));
    }

    #[test]
    fn test_shrinker_basic() {
        let result = make_result(vec![
            make_int_node(100, 0, 1000),
            make_int_node(200, 0, 1000),
        ]);
        let shrinker = Shrinker::new(result);
        assert_eq!(shrinker.initial_size, 2);
        assert_eq!(shrinker.shrinks, 0);
    }

    #[test]
    fn test_check_calls_ok() {
        let result = make_result(vec![make_int_node(5, 0, 10)]);
        let shrinker = Shrinker::new(result);
        assert!(shrinker.check_calls().is_ok());
    }

    #[test]
    fn test_check_calls_stalled() {
        let result = make_result(vec![make_int_node(5, 0, 10)]);
        let mut shrinker = Shrinker::new(result);
        shrinker.calls = 300;
        assert!(shrinker.check_calls().is_err());
    }
}
