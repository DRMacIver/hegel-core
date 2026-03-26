//! Choice tree for tracking shrink pass decisions.
//!
//! Records sequences of choices made during shrinking so we can track
//! what parts of a pass have been explored. Used to create Chooser
//! objects that passes use to make decisions.

use std::collections::HashMap;

/// Error raised when a branch in the choice tree is exhausted.
#[derive(Debug)]
pub struct DeadBranch;

/// A node in the choice tree.
pub struct TreeNode {
    pub children: HashMap<usize, TreeNode>,
    pub live_child_count: Option<usize>,
    pub n: Option<usize>,
}

impl TreeNode {
    pub fn new() -> Self {
        Self {
            children: HashMap::new(),
            live_child_count: None,
            n: None,
        }
    }

    pub fn dead() -> Self {
        Self {
            children: HashMap::new(),
            live_child_count: Some(0),
            n: None,
        }
    }

    pub fn exhausted(&self) -> bool {
        self.live_child_count == Some(0)
    }

    /// Get or create a child node.
    pub fn get_or_create_child(&mut self, key: usize) -> &mut TreeNode {
        self.children.entry(key).or_insert_with(TreeNode::new)
    }
}

impl Default for TreeNode {
    fn default() -> Self {
        Self::new()
    }
}

/// The choice tree tracks all paths explored during shrinking.
pub struct ChoiceTree {
    pub root: TreeNode,
}

impl ChoiceTree {
    pub fn new() -> Self {
        Self {
            root: TreeNode::new(),
        }
    }

    pub fn exhausted(&self) -> bool {
        self.root.exhausted()
    }
}

impl Default for ChoiceTree {
    fn default() -> Self {
        Self::new()
    }
}

/// Generate a selection order starting from `prefix`, preferring
/// to move left then wrapping right.
pub fn prefix_selection_order(prefix: &[usize]) -> Box<dyn Fn(usize, usize) -> Vec<usize>> {
    let prefix = prefix.to_vec();
    Box::new(move |depth: usize, n: usize| -> Vec<usize> {
        if depth < prefix.len() {
            let i = prefix[depth].min(n.saturating_sub(1));
            let mut order = Vec::with_capacity(n);
            // i down to 0
            for j in (0..=i).rev() {
                order.push(j);
            }
            // n-1 down to i+1
            for j in (i + 1..n).rev() {
                order.push(j);
            }
            order
        } else {
            (0..n).rev().collect()
        }
    })
}

/// Generate a random selection order.
pub fn random_selection_order(seed: u64) -> Box<dyn Fn(usize, usize) -> Vec<usize>> {
    use rand::prelude::*;
    use rand::rngs::SmallRng;

    let rng = std::sync::Mutex::new(SmallRng::seed_from_u64(seed));
    Box::new(move |_depth: usize, n: usize| -> Vec<usize> {
        let mut indices: Vec<usize> = (0..n).collect();
        indices.shuffle(&mut *rng.lock().unwrap());
        indices
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tree_node_new_not_exhausted() {
        let node = TreeNode::new();
        assert!(!node.exhausted());
    }

    #[test]
    fn test_tree_node_dead_is_exhausted() {
        let node = TreeNode::dead();
        assert!(node.exhausted());
    }

    #[test]
    fn test_choice_tree_new_not_exhausted() {
        let tree = ChoiceTree::new();
        assert!(!tree.exhausted());
    }

    #[test]
    fn test_prefix_selection_order() {
        let order_fn = prefix_selection_order(&[2]);
        let order = order_fn(0, 5);
        // Should start at 2, go down to 0, then up from 4 to 3
        assert_eq!(order, vec![2, 1, 0, 4, 3]);
    }

    #[test]
    fn test_prefix_selection_order_beyond_prefix() {
        let order_fn = prefix_selection_order(&[2]);
        let order = order_fn(1, 3);
        // Beyond prefix: just n-1 down to 0
        assert_eq!(order, vec![2, 1, 0]);
    }

    #[test]
    fn test_random_selection_order_covers_all() {
        let order_fn = random_selection_order(42);
        let order = order_fn(0, 5);
        let mut sorted = order.clone();
        sorted.sort();
        assert_eq!(sorted, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn test_tree_node_default_equals_new() {
        // Exercises Default::default() for TreeNode (lines 48-50)
        let node: TreeNode = Default::default();
        assert!(!node.exhausted());
        assert!(node.children.is_empty());
        assert_eq!(node.live_child_count, None);
        assert_eq!(node.n, None);
    }

    #[test]
    fn test_choice_tree_default_equals_new() {
        // Exercises Default::default() for ChoiceTree (lines 71-73)
        let tree: ChoiceTree = Default::default();
        assert!(!tree.exhausted());
    }

    #[test]
    fn test_get_or_create_child_creates_and_retrieves() {
        // Exercises get_or_create_child (lines 42-44)
        let mut node = TreeNode::new();
        {
            let child = node.get_or_create_child(7);
            assert!(!child.exhausted());
        }
        // Getting the same key again returns the existing child
        assert!(node.children.contains_key(&7));
        {
            let child2 = node.get_or_create_child(7);
            assert!(!child2.exhausted());
        }
        // A different key creates a new child
        node.get_or_create_child(3);
        assert!(node.children.contains_key(&3));
    }
}
