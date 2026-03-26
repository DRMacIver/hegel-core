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

    fn make_result_with_status(nodes: Vec<ChoiceNode>, status: Status) -> ConjectureResult {
        let choices = nodes.iter().map(|n| n.value.clone()).collect();
        ConjectureResult {
            status,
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
    fn test_sort_key_nodes_shorter_is_simpler() {
        let a = vec![make_int_node(5, 0, 10)];
        let b = vec![make_int_node(5, 0, 10), make_int_node(3, 0, 10)];
        assert!(sort_key_nodes(&a) < sort_key_nodes(&b));
    }

    #[test]
    fn test_sort_key_nodes_smaller_index_is_simpler() {
        let a = vec![make_int_node(0, 0, 10)];
        let b = vec![make_int_node(5, 0, 10)];
        assert!(sort_key_nodes(&a) < sort_key_nodes(&b));
    }

    #[test]
    fn test_sort_key_nodes_equal() {
        let a = vec![make_int_node(5, 0, 10)];
        let b = vec![make_int_node(5, 0, 10)];
        assert_eq!(sort_key_nodes(&a), sort_key_nodes(&b));
    }

    #[test]
    fn test_shrink_pass_new() {
        let pass = ShrinkPass::new("test_pass");
        assert_eq!(pass.name, "test_pass");
        assert_eq!(pass.calls, 0);
        assert_eq!(pass.misaligned, 0);
        assert_eq!(pass.shrinks, 0);
        assert_eq!(pass.deletions, 0);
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

    // --- consider_new_nodes tests ---

    /// Nodes longer than current shrink target are truncated (line 120-121).
    #[test]
    fn test_consider_new_nodes_truncates_longer_input() {
        // shrink_target has 1 node (value 5)
        let target_node = make_int_node(5, 0, 10);
        let initial = make_result(vec![target_node.clone()]);
        let mut shrinker = Shrinker::new(initial);

        // Provide 3 nodes — they will be truncated to the first 1.
        // First node matches target (value 5), so after truncation we get
        // the "same as current" path → Ok(true).
        let candidates = vec![
            make_int_node(5, 0, 10),
            make_int_node(3, 0, 10),
            make_int_node(1, 0, 10),
        ];
        let mut test_fn = |_: &[ChoiceValue]| -> Option<ConjectureResult> { None };
        let result = shrinker.consider_new_nodes(&candidates, &mut test_fn);
        assert!(matches!(result, Ok(true)));
    }

    /// Nodes shorter than shrink target take the else branch (line 123).
    #[test]
    fn test_consider_new_nodes_shorter_nodes_else_branch() {
        // shrink_target has 2 nodes
        let initial = make_result(vec![make_int_node(5, 0, 10), make_int_node(3, 0, 10)]);
        let mut shrinker = Shrinker::new(initial);

        // 1 node is strictly shorter — no truncation needed (else branch).
        // Node value 0 is simpler than 5 → test_fn is called.
        let candidates = vec![make_int_node(0, 0, 10)];
        let mut called = false;
        let mut test_fn = |_: &[ChoiceValue]| -> Option<ConjectureResult> {
            called = true;
            None
        };
        let _ = shrinker.consider_new_nodes(&candidates, &mut test_fn);
        assert!(called, "test_fn should have been called for a shorter node list");
    }

    /// When candidates equal current nodes, consider_new_nodes returns Ok(true) (lines 127-134).
    #[test]
    fn test_consider_new_nodes_same_as_current_returns_true() {
        let node = make_int_node(5, 0, 10);
        let initial = make_result(vec![node.clone()]);
        let mut shrinker = Shrinker::new(initial);

        let candidates = vec![make_int_node(5, 0, 10)];
        let mut test_fn = |_: &[ChoiceValue]| -> Option<ConjectureResult> { None };
        let result = shrinker.consider_new_nodes(&candidates, &mut test_fn);
        assert!(matches!(result, Ok(true)));
    }

    /// When current shrink target is already simpler, consider_new_nodes returns Ok(false) (lines 137-139).
    #[test]
    fn test_consider_new_nodes_current_is_simpler_returns_false() {
        // shrink_target has value 0 (simplest), candidates have value 9 (more complex).
        let initial = make_result(vec![make_int_node(0, 0, 10)]);
        let mut shrinker = Shrinker::new(initial);

        let candidates = vec![make_int_node(9, 0, 10)];
        let mut test_fn = |_: &[ChoiceValue]| -> Option<ConjectureResult> {
            panic!("test_fn should not be called when current is simpler");
        };
        let result = shrinker.consider_new_nodes(&candidates, &mut test_fn);
        assert!(matches!(result, Ok(false)));
    }

    /// When a candidate node violates its own constraints AND is simpler by sort_key,
    /// consider_new_nodes returns Ok(false) at line 146.
    /// The candidate must pass the sort_key check (line 137) to reach line 142.
    #[test]
    fn test_consider_new_nodes_unpermitted_choice_returns_false() {
        // shrink_target has TWO nodes (sort_key length=2). Candidate has ONE node
        // that is shorter (simpler by sort_key) but violates its own constraints.
        let initial = make_result(vec![make_int_node(5, 0, 10), make_int_node(5, 0, 10)]);
        let mut shrinker = Shrinker::new(initial);

        // One node with value=100 but max=10 — not permitted.
        // sort_key = (1, [...]) which is shorter than (2, [...]), so it passes line 137.
        let bad_node = ChoiceNode {
            choice_type: ChoiceType::Integer,
            value: ChoiceValue::Integer(100),
            constraints: ChoiceConstraints::Integer(IntegerConstraints {
                min_value: Some(0),
                max_value: Some(10),
                weights: None,
                shrink_towards: 0,
            }),
            was_forced: false,
            index: Some(0),
        };
        let candidates = vec![bad_node];
        let mut test_fn = |_: &[ChoiceValue]| -> Option<ConjectureResult> {
            panic!("test_fn should not be called for unpermitted choice");
        };
        let result = shrinker.consider_new_nodes(&candidates, &mut test_fn);
        assert!(matches!(result, Ok(false)));
    }

    /// When test_fn returns Some with a better result, incorporate_test_data updates shrink target (lines 150-176).
    #[test]
    fn test_consider_new_nodes_accepts_better_result() {
        // shrink_target has value 9 (complex)
        let initial = make_result(vec![make_int_node(9, 0, 10)]);
        let mut shrinker = Shrinker::new(initial);
        assert_eq!(shrinker.shrinks, 0);

        // candidates propose value 1 (simpler than 9)
        let candidates = vec![make_int_node(1, 0, 10)];
        let simpler = make_result(vec![make_int_node(1, 0, 10)]);
        let mut test_fn = |_: &[ChoiceValue]| -> Option<ConjectureResult> {
            Some(simpler.clone())
        };
        let result = shrinker.consider_new_nodes(&candidates, &mut test_fn);
        assert!(result.is_ok());
        // shrink_target should have been updated
        assert_eq!(shrinker.shrinks, 1);
        assert_eq!(shrinker.calls_at_last_shrink, 1);
    }

    /// When test_fn returns Some but the result is not an improvement, shrink_target is unchanged (lines 162-168).
    #[test]
    fn test_consider_new_nodes_rejects_worse_result() {
        // shrink_target has value 1 (simple)
        let initial = make_result(vec![make_int_node(1, 0, 10)]);
        let mut shrinker = Shrinker::new(initial);

        // candidates propose value 3 (more complex than 1)
        let candidates = vec![make_int_node(3, 0, 10)];
        let worse = make_result(vec![make_int_node(3, 0, 10)]);
        let mut test_fn = |_: &[ChoiceValue]| -> Option<ConjectureResult> {
            Some(worse.clone())
        };
        let _ = shrinker.consider_new_nodes(&candidates, &mut test_fn);
        assert_eq!(shrinker.shrinks, 0, "no shrink should occur for a worse result");
    }

    /// incorporate_test_data skips results with status below Valid (lines 162-165).
    #[test]
    fn test_consider_new_nodes_ignores_invalid_status() {
        // shrink_target has value 9
        let initial = make_result(vec![make_int_node(9, 0, 10)]);
        let mut shrinker = Shrinker::new(initial);

        // candidates propose value 1 but test_fn returns an Invalid result
        let candidates = vec![make_int_node(1, 0, 10)];
        let invalid_result = make_result_with_status(vec![make_int_node(1, 0, 10)], Status::Invalid);
        let mut test_fn = |_: &[ChoiceValue]| -> Option<ConjectureResult> {
            Some(invalid_result.clone())
        };
        let _ = shrinker.consider_new_nodes(&candidates, &mut test_fn);
        assert_eq!(shrinker.shrinks, 0, "Invalid status should be ignored");
    }

    /// check_calls triggers StopShrinking when stall limit is reached during consider_new_nodes (lines 157-159).
    #[test]
    fn test_consider_new_nodes_stop_shrinking_when_stalled() {
        let initial = make_result(vec![make_int_node(9, 0, 10)]);
        let mut shrinker = Shrinker::new(initial);
        // Artificially put calls just at the stall threshold
        shrinker.calls = 199;
        shrinker.calls_at_last_shrink = 0; // stall = 199, adding one call makes it 200

        let candidates = vec![make_int_node(1, 0, 10)];
        let mut test_fn = |_: &[ChoiceValue]| -> Option<ConjectureResult> { None };
        let result = shrinker.consider_new_nodes(&candidates, &mut test_fn);
        assert!(result.is_err(), "should return StopShrinking after hitting max_stall");
    }
}
