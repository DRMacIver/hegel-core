//! Shrinking strategies for reducing test case complexity.
//!
//! Each strategy manages a single value and attempts to simplify it
//! while maintaining a predicate.

pub mod choicetree;
pub mod integer;
pub mod float;
pub mod ordering;
pub mod collection;
