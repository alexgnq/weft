//! Each request has a stable identity across snapshots, and a target in this snapshot only.
use super::Column;
use crate::engine::{MissionView, SessionView};
use crate::mission::Stage;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    Change(usize),
    Agent(usize, usize),
    Pr(usize, usize, usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub key: String,
    pub since: i64,
    pub target: Target,
}

impl MissionView {
    pub fn needs_you(&self) -> bool {
        !self.m.closed_out
            && self.status.stage != Stage::Draft
            && self.status.needs.is_some()
            && (matches!(self.status.stage, Stage::Merged | Stage::Closed)
                || self.asking().is_some()
                || !self.pr.as_ref().is_some_and(|p| p.draft))
    }

    pub fn asking(&self) -> Option<&str> {
        if self.m.closed_out || matches!(self.status.stage, Stage::Merged | Stage::Closed) {
            return None;
        }
        [
            (&self.m.implementer.block, &self.implementer),
            (&self.m.reviewer.block, &self.reviewer),
        ]
        .into_iter()
        .find_map(|(block, state)| {
            block
                .as_deref()
                .filter(|_| state.as_deref() == Some("blocked"))
        })
    }

    pub fn label(&self) -> &'static str {
        if self.needs_you() {
            return match self.status.stage {
                _ if self.asking().is_some() => "Answer",
                Stage::Merged | Stage::Closed | Stage::Building => "Clean up",
                Stage::Ready => "Merge",
                Stage::Fixing if !self.threads.iter().any(|t| !t.resolved) => "Fix CI",
                _ => "Decide",
            };
        }
        match self.status.stage {
            Stage::Closed if self.pr.as_ref().is_some_and(|p| p.state == "MERGED") => "Merged",
            Stage::Closed => "Closed",
            Stage::Merged => "Merged",
            _ if self.pr.as_ref().is_some_and(|p| p.draft) => "Draft",
            Stage::Draft => "Draft",
            Stage::Building | Stage::Fixing => "Building",
            Stage::Ci => "CI",
            _ => "Review",
        }
    }

    fn request_key(&self) -> String {
        if let Some(block) = self.asking() {
            return format!("ask:{block}");
        }
        let kind = match self.status.stage {
            Stage::Verdicts => "findings",
            Stage::Fixing if self.threads.iter().any(|t| !t.resolved) => "threads",
            Stage::Fixing => "ci",
            Stage::Review => "review",
            Stage::Ready => "ready",
            Stage::Merged | Stage::Closed => "finish",
            _ => "missing",
        };
        format!("{kind}:{}", self.m.pr.as_ref().unwrap_or(&self.m.id))
    }
}

/// Preserve a request's age until the data that can resolve it has arrived.
pub fn waits(
    items: &[Item],
    previous: &BTreeMap<String, i64>,
    loading: impl Fn(&str) -> bool,
) -> BTreeMap<String, i64> {
    let mut waits: BTreeMap<_, _> = items.iter().map(|i| (i.key.clone(), i.since)).collect();
    for (key, &at) in previous {
        if let Some((_, url)) = key.split_once(':')
            && url.starts_with("https://")
            && loading(url)
        {
            waits.entry(key.clone()).or_insert(at);
        }
    }
    waits
}

pub fn queue(
    sessions: &[SessionView],
    missions: &[MissionView],
    first_seen: &BTreeMap<String, i64>,
    now: i64,
) -> Vec<Item> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |key: String, target, since: Option<i64>| {
        if seen.insert(key.clone()) {
            let since = first_seen.get(&key).copied().or(since).unwrap_or(now);
            items.push(Item { key, since, target });
        }
    };
    let mut owned = HashSet::new();
    for (i, m) in missions.iter().enumerate().filter(|(_, m)| !m.m.closed_out) {
        if let Some(url) = &m.m.pr {
            owned.insert(url);
        }
        if m.needs_you() {
            let since = m.asking().and_then(|block| {
                sessions
                    .iter()
                    .flat_map(|s| &s.groups)
                    .filter_map(|g| g.agent.as_ref())
                    .find(|a| a.block == block)
                    .and_then(|a| a.since)
            });
            add(m.request_key(), Target::Change(i), since);
        }
    }
    for (si, session) in sessions.iter().enumerate() {
        for (gi, group) in session.groups.iter().enumerate() {
            if let Some(agent) = &group.agent
                && agent.status.as_deref() == Some("blocked")
            {
                add(
                    format!("ask:{}", agent.block),
                    Target::Agent(si, gi),
                    agent.since,
                );
            }
            for (ci, card) in group.cards.iter().enumerate() {
                if card.column == Column::Needs && !owned.contains(&card.pr.url) {
                    add(format!("ci:{}", card.pr.url), Target::Pr(si, gi, ci), None);
                }
            }
        }
    }
    items.sort_unstable_by(|a, b| a.since.cmp(&b.since).then_with(|| a.key.cmp(&b.key)));
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    #[test]
    fn closed_and_merged_prs_need_cleanup_even_if_the_pr_was_a_draft() {
        for (state, stage, label) in [("CLOSED", Stage::Closed, "Closed"), ("MERGED", Stage::Merged, "Merged")] {
            let mut m = demo::view().missions.remove(0);
            let pr = m.pr.as_mut().unwrap();
            pr.state = state.into();
            pr.draft = true;
            m.m.closed_out = false;
            m.status.stage = stage;
            m.status.needs = Some(label.into());
            assert_eq!(m.label(), "Clean up");
            assert_eq!(queue(&[], std::slice::from_ref(&m), &BTreeMap::new(), 1)[0].target, Target::Change(0));
            m.m.closed_out = true;
            m.status.stage = Stage::Closed;
            assert_eq!(m.label(), label);
            assert!(queue(&[], &[m], &BTreeMap::new(), 2).is_empty());
        }
    }

    #[test]
    fn combines_changes_and_independent_requests_once_across_sessions() {
        let mut v = demo::view();
        let login = v
            .missions
            .iter()
            .position(|m| m.m.id == "sso-timeout")
            .unwrap();
        let export = v
            .missions
            .iter()
            .position(|m| m.m.id == "export-rounding")
            .unwrap();
        let mut other = v.sessions[1].clone();
        other.id = "s3".into();
        v.sessions.push(other);
        let now = v.inbox.last().unwrap().since + 120_000;
        let seen = waits(&v.inbox, &BTreeMap::new(), |_| false);
        v.inbox = queue(&v.sessions, &v.missions, &seen, now);
        assert_eq!(v.needs_count(), 4);
        assert!(
            v.inbox
                .iter()
                .all(|i| matches!(i.target, Target::Change(_)))
        );
        assert_eq!(v.inbox[1].target, Target::Change(login));
        assert_eq!(v.inbox[2].target, Target::Change(export));
        v.missions
            .retain(|m| m.m.id != "sso-timeout" && m.m.id != "export-rounding");
        v.inbox = queue(&v.sessions, &v.missions, &seen, now);
        assert_eq!(v.needs_count(), 4);
        assert_eq!(v.inbox[1].target, Target::Pr(1, 0, 0));
        assert_eq!(v.inbox[2].target, Target::Agent(0, 0));
        assert!(v.inbox.windows(2).all(|w| w[0].since < w[1].since));
    }

    #[test]
    fn reload_preserves_waits_but_resolution_and_changed_requests_reset_them() {
        let mut v = demo::view();
        let now = v.inbox.last().unwrap().since + 120_000;
        let saved = waits(&v.inbox, &BTreeMap::new(), |_| false);
        let startup = queue(&v.sessions[..1], &[], &saved, now);
        let partial = waits(&startup, &saved, |_| true);
        assert_eq!(queue(&v.sessions, &v.missions, &partial, now), v.inbox);

        let retry = v
            .missions
            .iter_mut()
            .find(|m| m.m.id == "retry-webhooks")
            .unwrap();
        retry.status.needs = Some("Send to builder".into());
        assert_eq!(
            queue(&v.sessions, &v.missions, &saved, now)[0].since,
            v.inbox[0].since
        );
        let resolved = waits(&startup, &saved, |_| false);
        assert_eq!(resolved.len(), 1);
        let again = queue(&v.sessions, &v.missions, &resolved, now);
        assert_eq!(again[0].key, "ask:export-rounding-impl");
        assert!(again[1..].iter().all(|i| i.since == now));
        let retry = v
            .missions
            .iter_mut()
            .find(|m| m.m.id == "retry-webhooks")
            .unwrap();
        retry.status.stage = Stage::Ready;
        retry.status.needs = Some("Merge on GitHub".into());
        let changed = queue(&v.sessions, &v.missions, &saved, now);
        assert_eq!(changed.last().unwrap().since, now);
    }
}
