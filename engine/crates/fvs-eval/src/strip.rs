//! Reveal the event vocabulary one PR at a time: a line ending in
//! `-- @since N` is dropped from the copy for PRs before N.

pub fn strip_since(src: &str, pr: u32) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.split_inclusive('\n') {
        if since(line).is_some_and(|n| n > pr) {
            continue;
        }
        out.push_str(line);
    }
    out
}

fn since(line: &str) -> Option<u32> {
    let t = line.trim_end();
    let i = t.rfind("-- @since ")?;
    t[i + "-- @since ".len()..].trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_lines_up_to_the_pr() {
        let src = "inductive Opt where\n  | retries (k : Nat)  -- @since 4\n  | priority (p : Int)  -- @since 6\n  deriving Repr\n";
        assert_eq!(strip_since(src, 1), "inductive Opt where\n  deriving Repr\n");
        assert_eq!(strip_since(src, 4), "inductive Opt where\n  | retries (k : Nat)  -- @since 4\n  deriving Repr\n");
        assert_eq!(strip_since(src, 8), src);
    }

    #[test]
    fn real_vocabulary_hides_later_features() {
        let src = include_str!("../../../../toolq-bench/interface/Toolq/Events.lean");
        let pr1 = strip_since(src, 1);
        for word in ["retries", "priority", "group", "Group", "full", "Full", "requeue", "workers (n", "batch", "maxPending", "put_many"] {
            assert!(!pr1.contains(word), "PR 1 copy mentions {word}");
        }
        assert!(pr1.contains("created"));
        assert!(strip_since(src, 3).contains("workers (n") && !strip_since(src, 3).contains("batchSize"));
        assert!(strip_since(src, 7).contains("groupAccepted"));
        assert!(!strip_since(src, 7).contains("full"));
    }
}
