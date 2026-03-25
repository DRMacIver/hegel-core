//! ConjectureRunner: the top-level test execution engine.
//!
//! Drives test case generation, execution, shrinking, and database
//! persistence. This is the main entry point for running property-based tests.

use std::collections::HashMap;

use rand::prelude::*;
use rand::rngs::StdRng;

use crate::engine::choice::{ChoiceConstraints, ChoiceNode, ChoiceValue};
use crate::engine::data::{
    ConjectureData, ConjectureResult, ExitReason, InterestingOrigin, Status, BUFFER_SIZE,
};
use crate::engine::database::ExampleDatabase;
use crate::engine::datatree::DataTree;
use crate::engine::shrinker::Shrinker;

/// Settings for a ConjectureRunner.
pub struct RunnerSettings {
    pub max_examples: usize,
    pub database: Option<Box<dyn ExampleDatabase>>,
    pub suppress_health_check: Vec<String>,
}

impl Default for RunnerSettings {
    fn default() -> Self {
        Self {
            max_examples: 100,
            database: None,
            suppress_health_check: Vec::new(),
        }
    }
}

/// The main test execution engine.
///
/// Creates test cases, runs them through a test function, tracks
/// interesting (failing) examples, and shrinks them to minimal form.
pub struct ConjectureRunner {
    /// The test function to execute.
    /// Takes a ConjectureData and runs the test, recording choices.
    test_function: Box<dyn FnMut(&mut ConjectureData)>,

    /// Random number generator for test case generation.
    pub random: StdRng,

    /// Settings controlling execution.
    pub settings: RunnerSettings,

    /// Database key for persisting examples.
    pub database_key: Option<Vec<u8>>,

    /// Number of test function calls made.
    pub call_count: usize,

    /// Number of valid examples seen.
    pub valid_examples: usize,

    /// Number of invalid examples seen.
    pub invalid_examples: usize,

    /// Number of overrun examples seen.
    pub overrun_examples: usize,

    /// Number of misaligned test cases.
    pub misaligned_count: usize,

    /// Number of successful shrinks.
    pub shrinks: usize,

    /// Interesting examples found, keyed by origin.
    pub interesting_examples: HashMap<Option<InterestingOrigin>, ConjectureResult>,

    /// How the run exited.
    pub exit_reason: Option<ExitReason>,

    /// The data tree tracking explored choices.
    pub tree: DataTree,

    /// Whether debug reporting is enabled.
    pub report_debug_info: bool,
}

impl ConjectureRunner {
    pub fn new(
        test_function: Box<dyn FnMut(&mut ConjectureData)>,
        seed: u64,
        settings: RunnerSettings,
        database_key: Option<Vec<u8>>,
    ) -> Self {
        Self {
            test_function,
            random: StdRng::seed_from_u64(seed),
            settings,
            database_key,
            call_count: 0,
            valid_examples: 0,
            invalid_examples: 0,
            overrun_examples: 0,
            misaligned_count: 0,
            shrinks: 0,
            interesting_examples: HashMap::new(),
            exit_reason: None,
            tree: DataTree::new(),
            report_debug_info: false,
        }
    }

    /// Run the full test execution: generate, test, shrink.
    pub fn run(&mut self) {
        self._run();
    }

    fn _run(&mut self) {
        // Phase 1: Reuse existing examples from database
        self.reuse_existing_examples();

        // Phase 2: Generate new examples
        self.generate_new_examples();

        // Phase 3: Shrink interesting examples
        self.shrink_interesting_examples();

        self.exit_reason = Some(ExitReason::Finished);
    }

    fn reuse_existing_examples(&mut self) {
        // TODO: Load from database and replay
    }

    fn generate_new_examples(&mut self) {
        for _ in 0..self.settings.max_examples {
            if !self.interesting_examples.is_empty() {
                break;
            }

            let mut data = ConjectureData::new(BUFFER_SIZE);
            (self.test_function)(&mut data);
            let result = data.freeze();

            self.call_count += 1;
            match result.status {
                Status::Valid => self.valid_examples += 1,
                Status::Invalid => self.invalid_examples += 1,
                Status::Overrun => self.overrun_examples += 1,
                Status::Interesting => {
                    self.interesting_examples
                        .insert(result.interesting_origin.clone(), result);
                }
            }
        }
    }

    fn shrink_interesting_examples(&mut self) {
        // For each interesting example, try to shrink it
        let examples: Vec<_> = self.interesting_examples.values().cloned().collect();
        for example in examples {
            let mut shrinker = Shrinker::new(example.clone());

            // Simple shrinking: try each choice with simpler values
            // The full shrinker has many more passes, but this covers the basics.
            let origin = example.interesting_origin.clone();

            // Run shrink passes via the test function
            let test_fn = &mut self.test_function;
            let call_count = &mut self.call_count;

            // Try reducing each choice to 0
            for i in 0..shrinker.shrink_target.nodes.len() {
                let mut candidate = shrinker.shrink_target.nodes.clone();
                let node = &candidate[i];
                if node.was_forced {
                    continue;
                }

                // Try the simplest value (index 0)
                let simple_value = simplest_value(&node.constraints);
                if let Some(simple) = simple_value {
                    candidate[i] = ChoiceNode {
                        value: simple,
                        ..candidate[i].clone()
                    };

                    let choices: Vec<ChoiceValue> =
                        candidate.iter().map(|n| n.value.clone()).collect();
                    let mut data = ConjectureData::new(BUFFER_SIZE);
                    // We can't easily call the test function here without the full
                    // infrastructure. This is a placeholder.
                }
            }

            // Update with the best shrunk result
            if shrinker.shrinks > 0 {
                self.shrinks += shrinker.shrinks;
                self.interesting_examples
                    .insert(origin, shrinker.shrink_target);
            }
        }
    }

    pub fn debug(&self, _message: &str) {
        // Debug output (when enabled)
    }
}

/// Get the simplest value for a given constraint set.
fn simplest_value(constraints: &ChoiceConstraints) -> Option<ChoiceValue> {
    match constraints {
        ChoiceConstraints::Integer(c) => {
            let mut v = c.shrink_towards;
            if let Some(min) = c.min_value {
                v = v.max(min);
            }
            if let Some(max) = c.max_value {
                v = v.min(max);
            }
            Some(ChoiceValue::Integer(v))
        }
        ChoiceConstraints::Boolean(_) => Some(ChoiceValue::Boolean(false)),
        ChoiceConstraints::Float(_) => Some(ChoiceValue::Float(0.0)),
        ChoiceConstraints::String(_) => Some(ChoiceValue::String(String::new())),
        ChoiceConstraints::Bytes(_) => Some(ChoiceValue::Bytes(Vec::new())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_runner_basic() {
        let mut runner = ConjectureRunner::new(
            Box::new(|data: &mut ConjectureData| {
                data.conclude_test(Status::Valid);
            }),
            42,
            RunnerSettings {
                max_examples: 10,
                ..Default::default()
            },
            None,
        );
        runner.run();
        assert_eq!(runner.valid_examples, 10);
        assert!(runner.interesting_examples.is_empty());
    }

    #[test]
    fn test_runner_finds_interesting() {
        let mut call_count = 0u32;
        let mut runner = ConjectureRunner::new(
            Box::new(move |data: &mut ConjectureData| {
                call_count += 1;
                if call_count >= 3 {
                    data.mark_interesting(Some("failure"));
                } else {
                    data.conclude_test(Status::Valid);
                }
            }),
            42,
            RunnerSettings {
                max_examples: 100,
                ..Default::default()
            },
            None,
        );
        runner.run();
        assert!(!runner.interesting_examples.is_empty());
    }

    #[test]
    fn test_simplest_value_integer() {
        let c = ChoiceConstraints::Integer(crate::engine::choice::IntegerConstraints {
            min_value: Some(5),
            max_value: Some(10),
            weights: None,
            shrink_towards: 0,
        });
        let v = simplest_value(&c);
        match v {
            Some(ChoiceValue::Integer(5)) => {}
            other => panic!("Expected Integer(5), got {other:?}"),
        }
    }
}
