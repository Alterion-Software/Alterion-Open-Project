//! Auto-schedule work into sprints: the maths behind a cross-project plan.
//!
//! ```text
//!   items, in rank order ─┐
//!   blockers (any team) ──┼─▶ fit ─▶ each item: a sprint, or why it has none
//!   sprints per team ─────┘         each sprint: load, capacity, over-commit
//!   (start, end, capacity)
//! ```
//!
//! An item goes into the first sprint of its team that
//!
//! 1. starts on or after the end of every sprint its blockers landed in, and
//! 2. still has room for it.
//!
//! Items are taken in rank order, except that an item never goes before its blockers: when a
//! blocker ranks lower it is placed first. An item bigger than any sprint's capacity goes alone
//! into the first empty sprint it may use, and that sprint is reported as over-committed. Items
//! already pinned to a sprint (it is running, or the person fixed it) keep it and use its room
//! first. Items in a dependency cycle, or behind a blocker that found no sprint, are not placed.
//!
//! Capacity is in whatever the team estimates in (story points or hours); this module only adds.

use std::collections::{BTreeMap, HashMap, HashSet};

/// One sprint a team can work in. `start` and `end` are day numbers on one shared timeline
/// (days since any fixed date), so sprints of different teams compare.
#[derive(Clone, Debug, PartialEq)]
pub struct FitSprint {
    pub team: usize,
    pub start: i64,
    pub end: i64,
    pub capacity: f64,
}

/// One item to place. `blockers` are indexes into the same item list.
#[derive(Clone, Debug, PartialEq)]
pub struct FitItem {
    pub team: usize,
    pub size: f64,
    pub rank: f64,
    pub blockers: Vec<usize>,
    /// An index into the sprint list this item must stay in.
    pub pinned: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Unplaced {
    /// The team has no sprint that starts late enough with room for it.
    NoRoom,
    /// A blocker found no sprint, so neither can this.
    BlockedBy(usize),
    /// The item is in a dependency cycle.
    Cycle,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SprintLoad {
    pub load: f64,
    pub capacity: f64,
    /// `load - capacity` when positive, else 0.
    pub over: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    /// Per item, in input order: the sprint index, or why it has none.
    pub placed: Vec<Result<usize, Unplaced>>,
    /// Per sprint, in input order.
    pub loads: Vec<SprintLoad>,
}

fn size_of(x: f64) -> f64 {
    if x.is_finite() && x > 0.0 { x } else { 0.0 }
}

/// Items in the order they are placed: rank order, with every item after its blockers. Returns
/// the order and the items left in cycles.
fn order(items: &[FitItem]) -> (Vec<usize>, HashSet<usize>) {
    let n = items.len();
    let mut waiting: Vec<usize> = vec![0; n];
    let mut unblocks: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, it) in items.iter().enumerate() {
        let mut seen = HashSet::new();
        for &b in &it.blockers {
            if b < n && b != i && seen.insert(b) {
                waiting[i] += 1;
                unblocks[b].push(i);
            }
        }
    }
    // Ready items keyed by (rank, index) so ties keep input order. f64 ranks are made orderable.
    let key = |i: usize| (ordered(items[i].rank), i);
    let mut ready: BTreeMap<(i64, usize), usize> = BTreeMap::new();
    for (i, w) in waiting.iter().enumerate() {
        if *w == 0 {
            ready.insert(key(i), i);
        }
    }
    let mut out = Vec::with_capacity(n);
    while let Some((_, i)) = ready.pop_first() {
        out.push(i);
        for &j in &unblocks[i] {
            waiting[j] -= 1;
            if waiting[j] == 0 {
                ready.insert(key(j), j);
            }
        }
    }
    let cyclic = (0..n).filter(|i| waiting[*i] > 0).collect();
    (out, cyclic)
}

/// A total order on ranks: NaN last, then by value.
fn ordered(r: f64) -> i64 {
    if r.is_nan() {
        return i64::MAX;
    }
    let b = r.to_bits() as i64;
    if b < 0 { !(b & i64::MAX) } else { b }
}

/// Place every item. Pure; the plan page and its tests call it the same way.
pub fn fit(items: &[FitItem], sprints: &[FitSprint]) -> Fit {
    let mut load: Vec<f64> = vec![0.0; sprints.len()];
    let mut count: Vec<usize> = vec![0; sprints.len()];
    let mut placed: Vec<Option<Result<usize, Unplaced>>> = vec![None; items.len()];
    // Pinned items first: they are where they are.
    for (i, it) in items.iter().enumerate() {
        if let Some(s) = it.pinned.filter(|s| *s < sprints.len()) {
            load[s] += size_of(it.size);
            count[s] += 1;
            placed[i] = Some(Ok(s));
        }
    }
    // Each team's sprints by start date.
    let mut by_team: HashMap<usize, Vec<usize>> = HashMap::new();
    for (s, sp) in sprints.iter().enumerate() {
        by_team.entry(sp.team).or_default().push(s);
    }
    for list in by_team.values_mut() {
        list.sort_by_key(|s| (sprints[*s].start, *s));
    }
    let (seq, cyclic) = order(items);
    for &i in &cyclic {
        if placed[i].is_none() {
            placed[i] = Some(Err(Unplaced::Cycle));
        }
    }
    for i in seq {
        if placed[i].is_some() {
            continue;
        }
        let it = &items[i];
        let mut earliest = i64::MIN;
        let mut stuck = None;
        for &b in &it.blockers {
            if b >= items.len() || b == i {
                continue;
            }
            match &placed[b] {
                Some(Ok(s)) => earliest = earliest.max(sprints[*s].end),
                _ => {
                    stuck = Some(b);
                    break;
                }
            }
        }
        if let Some(b) = stuck {
            placed[i] = Some(Err(Unplaced::BlockedBy(b)));
            continue;
        }
        let size = size_of(it.size);
        let options: Vec<usize> = by_team.get(&it.team).map(|l| l.iter().copied().filter(|s| sprints[*s].start >= earliest).collect()).unwrap_or_default();
        let room = |s: usize| sprints[s].capacity - load[s];
        let fits = options.iter().copied().find(|s| room(*s) + 1e-9 >= size);
        // Too big for any sprint: alone, in the first empty one.
        let chosen = fits.or_else(|| {
            if options.iter().all(|s| size > sprints[*s].capacity + 1e-9) {
                options.iter().copied().find(|s| count[*s] == 0)
            } else {
                None
            }
        });
        placed[i] = Some(match chosen {
            Some(s) => {
                load[s] += size;
                count[s] += 1;
                Ok(s)
            }
            None => Err(Unplaced::NoRoom),
        });
    }
    let loads = sprints
        .iter()
        .enumerate()
        .map(|(s, sp)| {
            let cap = size_of(sp.capacity);
            SprintLoad { load: load[s], capacity: cap, over: (load[s] - cap).max(0.0) }
        })
        .collect();
    Fit { placed: placed.into_iter().map(|p| p.unwrap_or(Err(Unplaced::NoRoom))).collect(), loads }
}

/// The load each sprint carries from items already in it, for the capacity view.
pub fn loads(assigned: &[(usize, f64)], sprints: &[FitSprint]) -> Vec<SprintLoad> {
    let mut load = vec![0.0; sprints.len()];
    for (s, size) in assigned {
        if *s < sprints.len() {
            load[*s] += size_of(*size);
        }
    }
    sprints
        .iter()
        .zip(load)
        .map(|(sp, l)| {
            let cap = size_of(sp.capacity);
            SprintLoad { load: l, capacity: cap, over: (l - cap).max(0.0) }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sp(team: usize, start: i64, cap: f64) -> FitSprint {
        FitSprint { team, start, end: start + 14, capacity: cap }
    }
    fn it(team: usize, size: f64, rank: f64) -> FitItem {
        FitItem { team, size, rank, blockers: vec![], pinned: None }
    }

    #[test]
    fn items_fill_sprints_in_rank_order() {
        let sprints = vec![sp(0, 0, 10.0), sp(0, 14, 10.0)];
        let items = vec![it(0, 5.0, 3.0), it(0, 8.0, 1.0), it(0, 2.0, 2.0)];
        let f = fit(&items, &sprints);
        // rank 1 (8) and rank 2 (2) fill sprint 0; rank 3 (5) spills into sprint 1.
        assert_eq!(f.placed, vec![Ok(1), Ok(0), Ok(0)]);
        assert_eq!(f.loads[0].load, 10.0);
        assert_eq!(f.loads[1].load, 5.0);
        assert_eq!(f.loads[0].over, 0.0);
    }

    #[test]
    fn a_smaller_item_backfills_room_left_earlier() {
        let sprints = vec![sp(0, 0, 10.0), sp(0, 14, 10.0)];
        let items = vec![it(0, 8.0, 1.0), it(0, 5.0, 2.0), it(0, 2.0, 3.0)];
        assert_eq!(fit(&items, &sprints).placed, vec![Ok(0), Ok(1), Ok(0)]);
    }

    #[test]
    fn a_blocker_on_another_team_pushes_the_item_later() {
        // Team 1's first sprint starts before team 0's first sprint ends.
        let sprints = vec![sp(0, 0, 10.0), sp(1, 7, 10.0), sp(1, 21, 10.0)];
        let mut b = it(1, 3.0, 1.0);
        b.blockers = vec![1];
        let items = vec![b, it(0, 3.0, 9.0)];
        let f = fit(&items, &sprints);
        // The blocker (rank 9) is placed first, in sprint 0 ending day 14; sprint 1 starts day 7, too early.
        assert_eq!(f.placed, vec![Ok(2), Ok(0)]);
    }

    #[test]
    fn an_item_bigger_than_any_sprint_goes_alone_and_is_over_committed() {
        let sprints = vec![sp(0, 0, 10.0), sp(0, 14, 10.0)];
        let items = vec![it(0, 4.0, 1.0), it(0, 25.0, 2.0)];
        let f = fit(&items, &sprints);
        assert_eq!(f.placed, vec![Ok(0), Ok(1)]);
        assert_eq!(f.loads[1].over, 15.0);
    }

    #[test]
    fn a_cycle_and_whatever_waits_on_it_are_not_placed() {
        let sprints = vec![sp(0, 0, 100.0)];
        let mut a = it(0, 1.0, 1.0);
        let mut b = it(0, 1.0, 2.0);
        let mut c = it(0, 1.0, 3.0);
        a.blockers = vec![1];
        b.blockers = vec![0];
        c.blockers = vec![1];
        let f = fit(&[a, b, c, it(0, 1.0, 4.0)], &sprints);
        assert_eq!(f.placed[0], Err(Unplaced::Cycle));
        assert_eq!(f.placed[1], Err(Unplaced::Cycle));
        assert_eq!(f.placed[2], Err(Unplaced::Cycle));
        assert_eq!(f.placed[3], Ok(0));
    }

    #[test]
    fn behind_an_unplaced_blocker_is_unplaced() {
        let sprints = vec![sp(0, 0, 5.0)];
        let mut b = it(0, 1.0, 2.0);
        b.blockers = vec![0];
        let f = fit(&[it(1, 3.0, 1.0), b], &sprints);
        assert_eq!(f.placed, vec![Err(Unplaced::NoRoom), Err(Unplaced::BlockedBy(0))]);
    }

    #[test]
    fn pinned_items_use_their_sprint_first() {
        let sprints = vec![sp(0, 0, 10.0), sp(0, 14, 10.0)];
        let mut p = it(0, 9.0, 50.0);
        p.pinned = Some(0);
        let f = fit(&[it(0, 3.0, 1.0), p], &sprints);
        assert_eq!(f.placed, vec![Ok(1), Ok(0)]);
    }

    #[test]
    fn no_sprints_means_no_room() {
        assert_eq!(fit(&[it(0, 1.0, 1.0)], &[]).placed, vec![Err(Unplaced::NoRoom)]);
    }

    #[test]
    fn loads_report_over_commit() {
        let sprints = vec![sp(0, 0, 10.0), sp(0, 14, 10.0)];
        let l = loads(&[(0, 6.0), (0, 7.0), (1, 2.0), (9, 1.0)], &sprints);
        assert_eq!(l[0], SprintLoad { load: 13.0, capacity: 10.0, over: 3.0 });
        assert_eq!(l[1].over, 0.0);
    }

    #[test]
    fn ranks_order_with_negatives_and_nan() {
        let mut v = [3.0, -1.0, f64::NAN, 0.0, -7.5];
        v.sort_by_key(|r| ordered(*r));
        assert_eq!(&v[..4], &[-7.5, -1.0, 0.0, 3.0]);
        assert!(v[4].is_nan());
    }
}
