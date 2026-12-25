//! Test code that a crate in another repository needs: `oms-export` in
//! quant-data-platform reads journals this harness writes. A git dependency
//! gives a crate, not a file of its `tests/`. Tests in this repository include
//! the harness by its path.

#[allow(clippy::new_without_default)]
#[path = "../../oms-core/tests/common/mod.rs"]
mod common;

pub use common::*;

/// Every journal event and its fields (C-TAIL).
pub const JOURNAL_EVENTS: &str = include_str!("../../../contracts/journal/events.toml");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_harness_runs_and_the_field_list_is_there() {
        assert!(config().instruments.contains_key(&iid("X")));
        assert!(JOURNAL_EVENTS.contains(".instrument"));
    }
}
