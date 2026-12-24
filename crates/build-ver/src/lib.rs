//! The number of this build. The lake keeps it next to the data a program
//! wrote (`collector_ver`, `verifier_ver`, `builder_ver`; lake contract 6),
//! so a date can be traced to the commit of the program that made it:
//! `git rev-list --reverse HEAD | sed -n <number>p` on the same branch.

/// The commit count of the checkout, as decimal text. `0`: built with
/// uncommitted changes or outside a git checkout, so no commit names it.
pub const BUILD_VER: &str = env!("BUILD_VER");

#[cfg(test)]
mod tests {
    #[test]
    fn the_build_number_is_a_whole_number() {
        assert!(super::BUILD_VER.parse::<u32>().is_ok());
    }
}
