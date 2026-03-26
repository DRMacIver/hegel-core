//! Core test case representation for the Hypothesis engine.
//!
//! ConjectureData tracks the choices made during a single test case execution,
//! including spans (hierarchical grouping), status, and target observations.

use std::collections::HashMap;

use crate::engine::choice::{
    ChoiceConstraints, ChoiceNode, ChoiceType, ChoiceValue,
};

/// The status of a test case execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    Overrun = 0,
    Invalid = 1,
    Valid = 2,
    Interesting = 3,
}

impl Status {
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "OVERRUN" => Some(Status::Overrun),
            "INVALID" => Some(Status::Invalid),
            "VALID" => Some(Status::Valid),
            "INTERESTING" => Some(Status::Interesting),
            _ => None,
        }
    }
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Status::Overrun => write!(f, "OVERRUN"),
            Status::Invalid => write!(f, "INVALID"),
            Status::Valid => write!(f, "VALID"),
            Status::Interesting => write!(f, "INTERESTING"),
        }
    }
}

/// Reason why the ConjectureRunner exited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitReason {
    MaxExamples,
    MaxIterations,
    MaxShrinks,
    Finished,
    Flaky,
}

/// Origin of an interesting (failing) test case, used to group failures.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InterestingOrigin(pub String);

/// Record of spans (hierarchical grouping of choices).
#[derive(Debug, Clone)]
pub struct Spans {
    pub starts: Vec<usize>,
    pub ends: Vec<usize>,
    pub depths: Vec<usize>,
    pub labels: Vec<u64>,
    pub label_indices: Vec<usize>,
    pub parentage: Vec<usize>,
    pub discarded: Vec<usize>,
    pub children: Vec<Vec<usize>>,
    pub trail: Vec<i64>,
}

impl Spans {
    pub fn new() -> Self {
        Self {
            starts: Vec::new(),
            ends: Vec::new(),
            depths: Vec::new(),
            labels: Vec::new(),
            label_indices: Vec::new(),
            parentage: Vec::new(),
            discarded: Vec::new(),
            children: Vec::new(),
            trail: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.starts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }
}

impl Default for Spans {
    fn default() -> Self {
        Self::new()
    }
}

/// Trail markers for recording span structure.
pub const TRAIL_STOP_SPAN_DISCARD: i64 = 0;
pub const TRAIL_STOP_SPAN_NO_DISCARD: i64 = 1;
pub const TRAIL_CHOICE: i64 = 2;

/// The result of a completed test case execution.
#[derive(Debug, Clone)]
pub struct ConjectureResult {
    pub status: Status,
    pub interesting_origin: Option<InterestingOrigin>,
    pub nodes: Vec<ChoiceNode>,
    pub choices: Vec<ChoiceValue>,
    pub target_observations: HashMap<String, f64>,
    pub spans: Spans,
    pub has_discards: bool,
}

/// Represents a single test case being executed.
///
/// Tracks all choices made (integers, floats, strings, etc.), the hierarchical
/// span structure, and the final status. This is the central data structure
/// that the test function, shrinker, and engine all interact with.
pub struct ConjectureData {
    /// Maximum number of choices before marking as overrun.
    pub max_length: usize,
    /// The choices made so far.
    pub nodes: Vec<ChoiceNode>,
    /// Stack of open span indices.
    span_stack: Vec<usize>,
    /// Current span depth.
    depth: usize,
    /// The spans structure.
    pub spans: Spans,
    /// Number of choices made.
    pub choice_count: usize,
    /// Current status.
    pub status: Option<Status>,
    /// Whether this data is frozen (no more choices allowed).
    pub frozen: bool,
    /// Target observations for targeted property-based testing.
    pub target_observations: HashMap<String, f64>,
    /// The origin of the interesting result, if any.
    pub interesting_origin: Option<InterestingOrigin>,
    /// Whether any spans were discarded.
    pub has_discards: bool,
    /// Label index map for deduplication.
    label_to_index: HashMap<u64, usize>,
    /// Counter for span indices.
    span_count: usize,
    /// Whether this is the final replay.
    pub is_final: bool,
}

/// Default max choices per test case (matches Hypothesis BUFFER_SIZE).
pub const BUFFER_SIZE: usize = 8 * 1024;

impl ConjectureData {
    pub fn new(max_length: usize) -> Self {
        Self {
            max_length,
            nodes: Vec::new(),
            span_stack: Vec::new(),
            depth: 0,
            spans: Spans::new(),
            choice_count: 0,
            status: None,
            frozen: false,
            target_observations: HashMap::new(),
            interesting_origin: None,
            has_discards: false,
            label_to_index: HashMap::new(),
            span_count: 0,
            is_final: false,
        }
    }

    pub fn for_choices(choices: &[ChoiceValue]) -> Self {
        let mut data = Self::new(BUFFER_SIZE);
        // In the real implementation, this would set up replay from choices.
        // For now, store the choices as nodes.
        data.max_length = choices.len();
        data
    }

    /// Start a new span with the given label.
    pub fn start_span(&mut self, label: u64) {
        assert!(!self.frozen);

        let label_index = self.get_or_create_label_index(label);
        let span_index = self.span_count;
        self.span_count += 1;

        self.spans.starts.push(self.choice_count);
        self.spans.ends.push(0); // filled on stop
        self.spans.depths.push(self.depth);
        self.spans.label_indices.push(label_index);
        let parent = self.span_stack.last().copied().unwrap_or(0);
        self.spans.parentage.push(parent);
        self.spans.children.push(Vec::new());

        if let Some(&parent_idx) = self.span_stack.last() {
            self.spans.children[parent_idx].push(span_index);
        }

        self.span_stack.push(span_index);
        self.depth += 1;

        self.spans.trail.push(TRAIL_CHOICE + 1 + label_index as i64);
    }

    /// Stop the current span.
    pub fn stop_span(&mut self, discard: bool) {
        assert!(!self.frozen);
        assert!(!self.span_stack.is_empty(), "No span to stop");

        let span_index = self.span_stack.pop().unwrap();
        self.spans.ends[span_index] = self.choice_count;
        self.depth -= 1;

        if discard {
            self.spans.discarded.push(span_index);
            self.has_discards = true;
            self.spans.trail.push(TRAIL_STOP_SPAN_DISCARD);
        } else {
            self.spans.trail.push(TRAIL_STOP_SPAN_NO_DISCARD);
        }
    }

    /// Record a choice.
    pub fn record_choice(
        &mut self,
        choice_type: ChoiceType,
        value: ChoiceValue,
        constraints: ChoiceConstraints,
        was_forced: bool,
    ) {
        assert!(!self.frozen);

        let node = ChoiceNode {
            choice_type,
            value,
            constraints,
            was_forced,
            index: Some(self.choice_count),
        };
        self.nodes.push(node);
        self.choice_count += 1;
        self.spans.trail.push(TRAIL_CHOICE);
    }

    /// Mark this test case as invalid (filtered out).
    pub fn mark_invalid(&mut self) {
        self.conclude_test(Status::Invalid);
    }

    /// Mark this test case as interesting (failing).
    pub fn mark_interesting(&mut self, origin: Option<&str>) {
        self.interesting_origin = origin.map(|s| InterestingOrigin(s.to_string()));
        self.conclude_test(Status::Interesting);
    }

    /// Conclude the test case with the given status.
    pub fn conclude_test(&mut self, status: Status) {
        assert!(!self.frozen, "Test already concluded");
        self.frozen = true;
        self.status = Some(status);
    }

    /// Freeze this data as a completed result.
    pub fn freeze(&mut self) -> ConjectureResult {
        if !self.frozen {
            self.conclude_test(Status::Valid);
        }
        ConjectureResult {
            status: self.status.unwrap(),
            interesting_origin: self.interesting_origin.clone(),
            nodes: self.nodes.clone(),
            choices: self.nodes.iter().map(|n| n.value.clone()).collect(),
            target_observations: self.target_observations.clone(),
            spans: self.spans.clone(),
            has_discards: self.has_discards,
        }
    }

    fn get_or_create_label_index(&mut self, label: u64) -> usize {
        if let Some(&idx) = self.label_to_index.get(&label) {
            return idx;
        }
        let idx = self.spans.labels.len();
        self.spans.labels.push(label);
        self.label_to_index.insert(label, idx);
        idx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_status_ordering() {
        assert!(Status::Overrun < Status::Invalid);
        assert!(Status::Invalid < Status::Valid);
        assert!(Status::Valid < Status::Interesting);
    }

    #[test]
    fn test_status_from_str() {
        assert_eq!(Status::from_str("VALID"), Some(Status::Valid));
        assert_eq!(Status::from_str("INTERESTING"), Some(Status::Interesting));
        assert_eq!(Status::from_str("INVALID"), Some(Status::Invalid));
        assert_eq!(Status::from_str("OVERRUN"), Some(Status::Overrun));
        assert_eq!(Status::from_str("nonsense"), None);
    }

    #[test]
    fn test_conjecture_data_basic() {
        let mut data = ConjectureData::new(100);
        assert!(!data.frozen);
        assert_eq!(data.choice_count, 0);

        data.start_span(42);
        data.record_choice(
            ChoiceType::Integer,
            ChoiceValue::Integer(5),
            ChoiceConstraints::Integer(crate::engine::choice::IntegerConstraints {
                min_value: Some(0),
                max_value: Some(10),
                weights: None,
                shrink_towards: 0,
            }),
            false,
        );
        data.stop_span(false);

        assert_eq!(data.choice_count, 1);
        assert_eq!(data.nodes.len(), 1);
    }

    #[test]
    fn test_conjecture_data_freeze() {
        let mut data = ConjectureData::new(100);
        data.record_choice(
            ChoiceType::Boolean,
            ChoiceValue::Boolean(true),
            ChoiceConstraints::Boolean(crate::engine::choice::BooleanConstraints { p: 0.5 }),
            false,
        );
        let result = data.freeze();
        assert_eq!(result.status, Status::Valid);
        assert_eq!(result.nodes.len(), 1);
    }

    #[test]
    fn test_conjecture_data_mark_invalid() {
        let mut data = ConjectureData::new(100);
        data.mark_invalid();
        assert!(data.frozen);
        assert_eq!(data.status, Some(Status::Invalid));
    }

    #[test]
    fn test_conjecture_data_mark_interesting() {
        let mut data = ConjectureData::new(100);
        data.mark_interesting(Some("test failure"));
        assert!(data.frozen);
        assert_eq!(data.status, Some(Status::Interesting));
        assert_eq!(
            data.interesting_origin,
            Some(InterestingOrigin("test failure".to_string()))
        );
    }

    #[test]
    fn test_span_nesting() {
        let mut data = ConjectureData::new(100);
        data.start_span(1);
        data.start_span(2);
        data.stop_span(false);
        data.stop_span(false);
        assert_eq!(data.spans.len(), 2);
        assert_eq!(data.spans.depths[0], 0);
        assert_eq!(data.spans.depths[1], 1);
    }

    #[test]
    fn test_span_discard() {
        let mut data = ConjectureData::new(100);
        data.start_span(1);
        data.stop_span(true);
        assert!(data.has_discards);
        assert_eq!(data.spans.discarded, vec![0]);
    }

    #[test]
    fn test_target_observations() {
        let mut data = ConjectureData::new(100);
        data.target_observations.insert("score".to_string(), 42.0);
        let result = data.freeze();
        assert_eq!(result.target_observations.get("score"), Some(&42.0));
    }

    #[test]
    fn test_status_display() {
        assert_eq!(format!("{}", Status::Overrun), "OVERRUN");
        assert_eq!(format!("{}", Status::Invalid), "INVALID");
        assert_eq!(format!("{}", Status::Valid), "VALID");
        assert_eq!(format!("{}", Status::Interesting), "INTERESTING");
    }

    #[test]
    fn test_spans_is_empty() {
        let spans = Spans::new();
        assert!(spans.is_empty());
    }

    #[test]
    fn test_spans_is_not_empty_after_start() {
        let mut data = ConjectureData::new(100);
        data.start_span(1);
        assert!(!data.spans.is_empty());
        data.stop_span(false);
    }

    #[test]
    fn test_spans_default() {
        let spans = Spans::default();
        assert!(spans.is_empty());
        assert_eq!(spans.len(), 0);
    }

    #[test]
    fn test_for_choices() {
        let choices = vec![ChoiceValue::Boolean(true), ChoiceValue::Integer(7)];
        let data = ConjectureData::for_choices(&choices);
        assert_eq!(data.max_length, choices.len());
        assert!(!data.frozen);
    }

    #[test]
    fn test_label_index_deduplication() {
        let mut data = ConjectureData::new(100);
        // Use the same label twice to hit the early-return branch in get_or_create_label_index.
        data.start_span(99);
        data.stop_span(false);
        data.start_span(99);
        data.stop_span(false);
        // Both spans share the same label index.
        assert_eq!(data.spans.label_indices[0], data.spans.label_indices[1]);
        // Only one unique label stored.
        assert_eq!(data.spans.labels.len(), 1);
    }
}
