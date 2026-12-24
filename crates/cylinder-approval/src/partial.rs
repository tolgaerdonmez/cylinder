//! Approving a request in part (contract 1.11): which capabilities can be picked, and whether a
//! list of allowed ones fits the request. Box, hub and command line all go by this.
//!
//! The *resource* of a capability is everything before its `#`. A **required** capability comes
//! along with the others of its resource: it is allowed exactly when one of them is.

use serde::{Deserialize, Serialize};

/// What `subject.partial` says: the request can be approved in part.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Partial {
    /// Capabilities of the request that are allowed exactly when another one of their resource is.
    pub required: Vec<String>,
}

fn resource(capability: &str) -> &str {
    capability.rsplit_once('#').map_or(capability, |(r, _)| r)
}

/// Whether `capabilities` has one with the resource of `of` that is not required itself.
fn has_companion(capabilities: &[String], required: &[String], of: &str) -> bool {
    capabilities
        .iter()
        .any(|c| resource(c) == resource(of) && !required.contains(c))
}

/// What a grant for `all` cannot work without: GitHub adds `metadata=read` to every token, so it
/// goes with any other access to the same repository or organization; and what a plugin says of its
/// own kinds, which the caller names in `along`.
#[must_use]
pub fn required(all: &[String], along: &[String]) -> Vec<String> {
    let implied = |c: &&String| {
        (c.starts_with("github:") && c.ends_with("#metadata=read")) || along.contains(c)
    };
    let candidates: Vec<String> = all.iter().filter(implied).cloned().collect();
    let mut out: Vec<String> = Vec::new();
    for c in &candidates {
        if has_companion(all, &candidates, c) && !out.contains(c) {
            out.push(c.clone());
        }
    }
    out
}

/// The offer a request for `all` makes, with `along` as in [`required`]; `None` when there is nothing
/// to pick apart.
#[must_use]
pub fn offer(all: &[String], along: &[String]) -> Option<Partial> {
    let required = required(all, along);
    let mut free: Vec<&String> = all.iter().filter(|c| !required.contains(c)).collect();
    free.sort_unstable();
    free.dedup();
    (free.len() > 1).then_some(Partial { required })
}

/// `picked` with those of `required`, which the request names, that come along, each once.
#[must_use]
pub fn complete(required: &[String], picked: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let along = required
        .iter()
        .filter(|r| has_companion(picked, required, r));
    for c in picked.iter().chain(along) {
        if !out.contains(c) {
            out.push(c.clone());
        }
    }
    out
}

/// Whether `allowed` is a proper answer to a request for `all`: some of its exact strings, none
/// twice, and each of `required` exactly with its companions.
///
/// # Errors
/// What is wrong with the list, for people.
pub fn check(all: &[String], required: &[String], allowed: &[String]) -> Result<(), String> {
    if allowed.is_empty() {
        return Err("no capability is allowed; deny the request instead".to_owned());
    }
    for (i, c) in allowed.iter().enumerate() {
        if !all.contains(c) {
            return Err(format!("the request does not ask for `{c}`"));
        }
        if allowed.iter().take(i).any(|earlier| earlier == c) {
            return Err(format!("`{c}` is named twice"));
        }
    }
    for r in required {
        match (allowed.contains(r), has_companion(allowed, required, r)) {
            (false, true) => return Err(format!("the rest does not work without `{r}`")),
            (true, false) => return Err(format!("`{r}` cannot be allowed alone")),
            _ => {}
        }
    }
    Ok(())
}

/// Whether what a request offers fits what it asks for.
pub(crate) fn fits(partial: &Partial, all: &[String]) -> bool {
    partial
        .required
        .iter()
        .all(|r| all.contains(r) && has_companion(all, &partial.required, r))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    const APP: &str = "github:acme/app#contents=write";
    const APP_ISSUES: &str = "github:acme/app#issues=write";
    const APP_META: &str = "github:acme/app#metadata=read";
    const LIB: &str = "github:acme/lib#contents=write";
    const LIB_META: &str = "github:acme/lib#metadata=read";
    const KEY: &str = "secret:acme/ops/agent/key#read";

    #[test]
    fn only_metadata_comes_along_and_only_with_company() {
        let all = caps(&[APP, APP_META, LIB_META, KEY, "k8s:prod#metadata=read"]);
        assert_eq!(required(&all, &[]), caps(&[APP_META]));
    }

    #[test]
    fn an_offer_needs_something_to_pick() {
        assert_eq!(offer(&caps(&[APP, APP_META]), &[]), None);
        assert_eq!(offer(&caps(&[APP, APP, APP_META]), &[]), None);
        assert_eq!(offer(&[], &[]), None);
        let some = offer(&caps(&[APP, APP_ISSUES, APP_META]), &[]).unwrap();
        assert_eq!(some.required, caps(&[APP_META]));
        assert_eq!(offer(&caps(&[APP, KEY]), &[]).unwrap().required, caps(&[]));
    }

    /// A plugin may say it of a capability of its own; the caller vouches that it is one.
    #[test]
    fn what_a_plugin_says_comes_along() {
        let (deploy, logs) = ("web:prod#deploy", "web:prod#logs=read");
        let all = caps(&[KEY, deploy, logs]);
        assert_eq!(required(&all, &caps(&[logs])), caps(&[logs]));
        assert_eq!(required(&caps(&[KEY, logs]), &caps(&[logs])), caps(&[]));
        let offer = offer(&all, &caps(&[logs])).unwrap();
        assert_eq!(
            complete(&offer.required, &caps(&[deploy])),
            caps(&[deploy, logs])
        );
        check(&all, &offer.required, &caps(&[KEY, logs])).unwrap_err();
    }

    #[test]
    fn a_list_is_a_subset_that_works() {
        let all = caps(&[APP, APP_ISSUES, APP_META, LIB, LIB_META, KEY]);
        let ok = |allowed: &[&str]| check(&all, &required(&all, &[]), &caps(allowed)).is_ok();
        assert!(ok(&[APP, APP_META]));
        assert!(ok(&[APP_META, APP_ISSUES, KEY]));
        assert!(ok(&[KEY]));
        assert!(ok(&[LIB, LIB_META, KEY, APP_META, APP_ISSUES, APP]), "all");
        for bad in [
            &[][..],
            &[APP],
            &[APP_META],
            &[APP, APP_META, LIB_META],
            &[APP, APP_META, KEY, KEY],
            &[APP, APP_META, "github:acme/app#administration=write"],
            &[KEY, "secret:acme/ops/agent/KEY#read"],
            &[KEY, ""],
        ] {
            assert!(!ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn completing_adds_what_comes_along() {
        let all = caps(&[APP, APP_META, LIB, LIB_META, KEY]);
        let along = required(&all, &[]);
        assert_eq!(complete(&along, &caps(&[APP, APP])), caps(&[APP, APP_META]));
        assert_eq!(complete(&along, &caps(&[KEY])), caps(&[KEY]));
        // It adds nothing that would make a wrong pick right.
        let widened = complete(&along, &caps(&["github:acme/x#contents=write"]));
        check(&all, &required(&all, &[]), &widened).unwrap_err();
    }
}
