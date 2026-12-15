#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerTarget {
    Slot(u64),
    Session {
        host_id: String,
        session: crate::Session,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerCandidate {
    pub target: PickerTarget,
    pub title: String,
    pub subtitle: String,
    pub search_fields: Vec<String>,
    pub badge: Option<String>,
    pub color: crate::Rgb,
    pub is_active: bool,
    pub is_connected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScoredCandidate {
    pub index: usize,
    pub score: i32,
}

/// Filter and rank candidates using case-insensitive orderless multi-token
/// matching (space-separated tokens must all match via prefix, substring, or
/// subsequence across a candidate's title, subtitle, or extra search fields).
pub fn filter_candidates(candidates: &[PickerCandidate], query: &str) -> Vec<ScoredCandidate> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| t.to_ascii_lowercase())
        .collect();

    if tokens.is_empty() {
        return candidates
            .iter()
            .enumerate()
            .map(|(index, _)| ScoredCandidate { index, score: 0 })
            .collect();
    }

    let mut matches = Vec::new();
    for (index, candidate) in candidates.iter().enumerate() {
        if let Some(score) = score_candidate(candidate, &tokens) {
            matches.push(ScoredCandidate { index, score });
        }
    }

    matches.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.index.cmp(&b.index)));
    matches
}

fn score_candidate(candidate: &PickerCandidate, tokens: &[String]) -> Option<i32> {
    let title_lower = candidate.title.to_ascii_lowercase();
    let subtitle_lower = candidate.subtitle.to_ascii_lowercase();
    let fields_lower: Vec<String> = candidate
        .search_fields
        .iter()
        .map(|f| f.to_ascii_lowercase())
        .collect();

    let mut total = 0;
    for token in tokens {
        let mut best = score_field(&title_lower, token, 40);
        if let Some(sub) = score_field(&subtitle_lower, token, 15) {
            best = Some(best.map_or(sub, |cur| cur.max(sub)));
        }
        for field in &fields_lower {
            if let Some(extra) = score_field(field, token, 0) {
                best = Some(best.map_or(extra, |cur| cur.max(extra)));
            }
        }
        total += best?;
    }

    // Prefer already-open slots slightly over unopened sessions on ties.
    if matches!(candidate.target, PickerTarget::Slot(_)) {
        total += 5;
    }

    Some(total)
}

fn score_field(haystack: &str, needle: &str, field_bonus: i32) -> Option<i32> {
    if haystack.is_empty() || needle.is_empty() {
        return None;
    }

    if haystack == needle {
        return Some(200 + field_bonus);
    }

    if haystack.starts_with(needle) {
        return Some(160 + field_bonus);
    }

    if let Some(pos) = haystack.find(needle) {
        let word_boundary = pos == 0
            || haystack[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| !c.is_alphanumeric());
        let base = if word_boundary { 130 } else { 100 };
        let penalty = (pos.min(40)) as i32;
        return Some(base + field_bonus - penalty);
    }

    fuzzy_subsequence_score(haystack, needle).map(|s| s + field_bonus)
}

fn fuzzy_subsequence_score(haystack: &str, needle: &str) -> Option<i32> {
    let mut needle_chars = needle.chars();
    let mut target = needle_chars.next()?;
    let mut prev_matched = false;
    let mut prev_boundary = true;
    let mut score = 40;
    let mut first_pos: Option<usize> = None;

    for (idx, ch) in haystack.chars().enumerate() {
        if ch == target {
            if first_pos.is_none() {
                first_pos = Some(idx);
            }
            if prev_matched {
                score += 12;
            }
            if prev_boundary {
                score += 15;
            }
            match needle_chars.next() {
                Some(next) => target = next,
                None => {
                    let spread = idx.saturating_sub(first_pos.unwrap_or(0));
                    return Some((score - spread.min(35) as i32).max(1));
                }
            }
            prev_matched = true;
        } else {
            prev_matched = false;
        }
        prev_boundary = !ch.is_alphanumeric();
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rgb, Session};

    fn slot_candidate(id: u64, title: &str, subtitle: &str, extra: &[&str]) -> PickerCandidate {
        PickerCandidate {
            target: PickerTarget::Slot(id),
            title: title.into(),
            subtitle: subtitle.into(),
            search_fields: extra.iter().map(|s| (*s).into()).collect(),
            badge: Some(format!("Alt+{id}")),
            color: Rgb::new(0x34, 0xD3, 0x99),
            is_active: false,
            is_connected: true,
        }
    }

    #[test]
    fn empty_query_preserves_original_order() {
        let items = vec![
            slot_candidate(1, "railbird-sf", "local · tmux", &["visor"]),
            slot_candidate(2, "jimi-hendnix", "connected", &["visor"]),
        ];
        let ranked = filter_candidates(&items, "   ");
        let indices: Vec<usize> = ranked.iter().map(|m| m.index).collect();
        assert_eq!(indices, vec![0, 1]);
    }

    #[test]
    fn supports_orderless_multi_token_matching_across_fields() {
        let items = vec![
            slot_candidate(1, "railbird-sf", "local", &["visor", "tmux"]),
            slot_candidate(2, "build-tab", "jimi-hendnix · tmux", &["visor-tab-2"]),
            slot_candidate(3, "jimi-hendnix", "connected", &["visor", "tmux"]),
        ];
        let ranked = filter_candidates(&items, "jimi build");
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].index, 1);

        let reversed = filter_candidates(&items, "build jimi");
        assert_eq!(reversed.len(), 1);
        assert_eq!(reversed[0].index, 1);
    }

    #[test]
    fn ranks_prefix_matches_ahead_of_substrings_and_fuzzy_matches() {
        let items = vec![
            slot_candidate(1, "my-strixi-notes", "tab", &[]),
            slot_candidate(2, "s-t-r-i-x", "tab", &[]),
            slot_candidate(3, "strixi-minaj", "connected", &[]),
        ];
        let ranked = filter_candidates(&items, "strix");
        let indices: Vec<usize> = ranked.iter().map(|m| m.index).collect();
        assert_eq!(indices, vec![2, 0, 1]);
    }

    #[test]
    fn matches_fuzzy_initials_and_prefers_open_slots_on_ties() {
        let items = vec![
            PickerCandidate {
                target: PickerTarget::Session {
                    host_id: "railbird-sf".into(),
                    session: Session::Tmux("visor".into()),
                },
                title: "visor".into(),
                subtitle: "railbird-sf · tmux".into(),
                search_fields: vec!["railbird-sf".into(), "tmux".into()],
                badge: None,
                color: Rgb::new(0x08, 0x91, 0xB2),
                is_active: false,
                is_connected: false,
            },
            slot_candidate(1, "visor", "railbird-sf · tmux", &["railbird-sf"]),
            slot_candidate(2, "jay-lenovo", "connected", &[]),
        ];

        let ranked = filter_candidates(&items, "visor");
        assert_eq!(ranked[0].index, 1);
        assert_eq!(ranked[1].index, 0);

        let fuzzy = filter_candidates(&items, "jl");
        assert_eq!(fuzzy.len(), 1);
        assert_eq!(fuzzy[0].index, 2);
    }
}
