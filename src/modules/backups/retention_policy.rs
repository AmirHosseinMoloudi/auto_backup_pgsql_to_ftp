use chrono::{DateTime, Utc};

const MAX_PRUNE_PER_RUN: usize = 100;

/// Minimal metadata needed to decide which old backups to prune.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneCandidate {
    pub id: i64,
    pub remote_path: String,
    pub finished_at: DateTime<Utc>,
}

/// Returns the oldest candidates beyond the newest `keep_last`, capped at 100 per run.
#[must_use]
pub fn select_to_prune(candidates: &[PruneCandidate], keep_last: usize) -> Vec<PruneCandidate> {
    if candidates.len() <= keep_last {
        return Vec::new();
    }
    let mut sorted = candidates.to_vec();
    // Sort newest-first; tie-break deterministically by higher id first.
    sorted.sort_by(|a, b| {
        b.finished_at
            .cmp(&a.finished_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    // Drain the tail (oldest beyond `keep_last`), returned oldest-first up to 100.
    let mut to_prune = sorted.split_off(keep_last);
    to_prune.reverse();
    to_prune.truncate(MAX_PRUNE_PER_RUN);
    to_prune
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn cand(id: i64, secs: i64) -> PruneCandidate {
        PruneCandidate {
            id,
            remote_path: format!("/backups/main/run{id}.dump"),
            finished_at: Utc.timestamp_opt(secs, 0).unwrap(),
        }
    }

    #[test]
    fn keeps_newest_and_prunes_oldest() {
        let items = vec![cand(1, 100), cand(3, 300), cand(2, 200), cand(4, 400)];
        let pruned = select_to_prune(&items, 2);
        let ids: Vec<i64> = pruned.into_iter().map(|c| c.id).collect();
        assert_eq!(ids, vec![1, 2]);
    }

    #[test]
    fn caps_batch_at_100() {
        let items: Vec<PruneCandidate> = (1..=120).map(|i| cand(i, i * 10)).collect();
        let pruned = select_to_prune(&items, 5);
        assert_eq!(pruned.len(), 100);
        assert_eq!(pruned.first().unwrap().id, 1);
    }

    #[test]
    fn returns_empty_when_within_keep_last() {
        let items = vec![cand(1, 100), cand(2, 200)];
        assert_eq!(select_to_prune(&items, 2), Vec::new());
        assert_eq!(select_to_prune(&items, 5), Vec::new());
    }
}
