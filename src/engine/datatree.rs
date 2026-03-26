//! DataTree: tracks the structured history of draws across test runs.
//!
//! Used by ConjectureRunner to generate novel prefixes — sequences of
//! choices that haven't been tried before.

use std::collections::HashMap;

use rand::prelude::*;
use rand::rngs::StdRng;

use crate::engine::choice::{ChoiceConstraints, ChoiceType, ChoiceValue};
use crate::engine::data::{InterestingOrigin, Status};

/// Maximum number of children before we consider a node "effectively infinite".
pub const MAX_CHILDREN_EFFECTIVELY_INFINITE: usize = 10_000_000;

/// Exception raised when the tree encounters behavior it hasn't seen before.
#[derive(Debug)]
pub struct PreviouslyUnseenBehaviour;

impl std::fmt::Display for PreviouslyUnseenBehaviour {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PreviouslyUnseenBehaviour")
    }
}

impl std::error::Error for PreviouslyUnseenBehaviour {}

/// Transition at the end of a TreeNode — what happens after the stored choices.
#[derive(Debug, Clone)]
pub enum Transition {
    /// We don't know yet what comes next.
    Unknown,
    /// Multiple choices are possible here.
    Branch(Branch),
    /// The test case concluded.
    Conclusion(Conclusion),
    /// This subtree has been killed (not worth exploring).
    Killed,
}

/// A branch point where multiple choices can be made.
#[derive(Debug, Clone)]
pub struct Branch {
    pub choice_type: ChoiceType,
    pub constraints: ChoiceConstraints,
    pub children: HashMap<ChoiceKey, TreeNode>,
    pub max_children: usize,
}

/// A concluded test case.
#[derive(Debug, Clone)]
pub struct Conclusion {
    pub status: Status,
    pub interesting_origin: Option<InterestingOrigin>,
}

/// Key for storing choice values in the tree's hash maps.
/// Needs to be hashable, unlike ChoiceValue directly.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChoiceKey {
    Integer(i128),
    Float(u64), // bits
    String(String),
    Bytes(Vec<u8>),
    Boolean(bool),
}

impl From<&ChoiceValue> for ChoiceKey {
    fn from(v: &ChoiceValue) -> Self {
        match v {
            ChoiceValue::Integer(i) => ChoiceKey::Integer(*i),
            ChoiceValue::Float(f) => ChoiceKey::Float(f.to_bits()),
            ChoiceValue::String(s) => ChoiceKey::String(s.clone()),
            ChoiceValue::Bytes(b) => ChoiceKey::Bytes(b.clone()),
            ChoiceValue::Boolean(b) => ChoiceKey::Boolean(*b),
        }
    }
}

/// A node in the radix tree.
///
/// Stores a sequence of choices (compacted when only one child exists)
/// and a transition to what comes next.
#[derive(Debug, Clone)]
pub struct TreeNode {
    pub choice_types: Vec<ChoiceType>,
    pub constraints: Vec<ChoiceConstraints>,
    pub values: Vec<ChoiceValue>,
    pub forced: Vec<usize>, // indices of forced values
    pub transition: Transition,
    pub is_exhausted: bool,
}

impl TreeNode {
    pub fn new() -> Self {
        Self {
            choice_types: Vec::new(),
            constraints: Vec::new(),
            values: Vec::new(),
            forced: Vec::new(),
            transition: Transition::Unknown,
            is_exhausted: false,
        }
    }
}

impl Default for TreeNode {
    fn default() -> Self {
        Self::new()
    }
}

/// The DataTree tracks all explored choice sequences.
///
/// It stores them as a radix tree for space efficiency, and provides
/// `generate_novel_prefix` to produce unexplored choice sequences.
pub struct DataTree {
    pub root: TreeNode,
}

impl DataTree {
    pub fn new() -> Self {
        Self {
            root: TreeNode::new(),
        }
    }

    /// Whether the entire tree has been explored.
    pub fn is_exhausted(&self) -> bool {
        self.root.is_exhausted
    }
}

impl Default for DataTree {
    fn default() -> Self {
        Self::new()
    }
}

/// Observer that records choices into a DataTree.
///
/// Used as a DataObserver on ConjectureData to build up the tree
/// as test cases are executed.
pub struct TreeRecordingObserver {
    // Placeholder — the full implementation tracks the current position
    // in the tree and records each choice as it's made.
    pub tree_complete: bool,
}

impl TreeRecordingObserver {
    pub fn new() -> Self {
        Self {
            tree_complete: false,
        }
    }
}

impl Default for TreeRecordingObserver {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_tree_not_exhausted() {
        let tree = DataTree::new();
        assert!(!tree.is_exhausted());
    }

    #[test]
    fn test_tree_node_default() {
        let node = TreeNode::new();
        assert!(node.choice_types.is_empty());
        assert!(!node.is_exhausted);
        assert!(matches!(node.transition, Transition::Unknown));
    }

    #[test]
    fn test_choice_key_from_value() {
        let key = ChoiceKey::from(&ChoiceValue::Integer(42));
        assert_eq!(key, ChoiceKey::Integer(42));

        let key = ChoiceKey::from(&ChoiceValue::Boolean(true));
        assert_eq!(key, ChoiceKey::Boolean(true));
    }

    #[test]
    fn test_previously_unseen_behaviour_display() {
        let err = PreviouslyUnseenBehaviour;
        assert_eq!(format!("{}", err), "PreviouslyUnseenBehaviour");
    }

    #[test]
    fn test_choice_key_from_float() {
        let f = 3.14f64;
        let key = ChoiceKey::from(&ChoiceValue::Float(f));
        assert_eq!(key, ChoiceKey::Float(f.to_bits()));
    }

    #[test]
    fn test_choice_key_from_string() {
        let key = ChoiceKey::from(&ChoiceValue::String("hello".to_string()));
        assert_eq!(key, ChoiceKey::String("hello".to_string()));
    }

    #[test]
    fn test_choice_key_from_bytes() {
        let key = ChoiceKey::from(&ChoiceValue::Bytes(vec![1, 2, 3]));
        assert_eq!(key, ChoiceKey::Bytes(vec![1, 2, 3]));
    }

    #[test]
    fn test_tree_node_default_trait() {
        let node = TreeNode::default();
        assert!(node.choice_types.is_empty());
        assert!(!node.is_exhausted);
        assert!(matches!(node.transition, Transition::Unknown));
    }

    #[test]
    fn test_data_tree_default() {
        let tree = DataTree::default();
        assert!(!tree.is_exhausted());
    }

    #[test]
    fn test_tree_recording_observer_new() {
        let observer = TreeRecordingObserver::new();
        assert!(!observer.tree_complete);
    }

    #[test]
    fn test_tree_recording_observer_default() {
        let observer = TreeRecordingObserver::default();
        assert!(!observer.tree_complete);
    }
}
