//! The built-in rule layer compiled into `cy`.

use super::rules::{Rule, RuleSet};
use super::verdict::Verdict;

/// The built-in rules: anything labelled `env=prod` is `strong`, locked.
#[must_use]
pub fn rules() -> RuleSet {
    RuleSet::of(vec![
        Rule::new("*", Verdict::Strong)
            .with_labels(&["env=prod"])
            .locked(),
    ])
}
