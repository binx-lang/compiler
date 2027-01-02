//! Shared tables (std/shared.bx) in the interpreter: what runtime/table.c
//! does, with one process running at a time, so no locks and no copies.

use crate::interp::{shared, MKey, V};
use std::collections::{BTreeMap, VecDeque};

/// What `bytes()` says an entry takes here.
const ITEM: i64 = 128;

struct Item {
    value: V,
    version: i64,
    /// ms: when it ends, 0 for never.
    until: i64,
    /// ms without a read after which it ends, 0 for never.
    idle: i64,
    /// ms: from when it's old, 0 for never.
    fresh: i64,
    last: i64,
    reads: i64,
    /// Since a limit last looked.
    read: bool,
    /// Its place in the line: a higher one leaves later.
    stamp: i64,
    /// `value` is who computes it, and nobody reads it.
    claim: Claim,
}

#[derive(Clone, Copy, PartialEq)]
enum Claim {
    No,
    Claimed,
    /// Somebody waits for it.
    Wanted,
}

/// Why an entry left: as in runtime/table.c.
#[derive(Clone, Copy, PartialEq)]
enum Why {
    Replaced,
    Ended,
    Evicted,
}

impl Item {
    fn timed(&self) -> bool {
        self.claim == Claim::No && (self.until | self.idle | self.fresh) != 0
    }

    fn there(&self, now: i64) -> bool {
        self.claim == Claim::No && !self.ended(now)
    }

    fn ended(&self, now: i64) -> bool {
        (self.until != 0 && now >= self.until) || (self.idle != 0 && now - self.last >= self.idle)
    }

    /// shared.Found: the value, its version, and whether it's old.
    fn found(&self, old: bool) -> V {
        V::Struct(shared(vec![
            self.value.clone(),
            V::Int(self.version),
            V::Bool(old),
        ]))
    }
}

#[derive(Default)]
pub struct Table {
    items: BTreeMap<MKey, Item>,
    version: i64,
    hits: i64,
    misses: i64,
    /// After `follow`: what left on its own, and why.
    follow: bool,
    aside: VecDeque<(MKey, Item, Why)>,
    /// So many were taken from `aside`: its first one is the next.
    taken: i64,
    /// At most so many entries, 0 for any number.
    limit: i64,
    chances: i64,
    stamp: i64,
    evicted: i64,
    ended: i64,
    news: bool,
    alarm: bool,
    /// So many versions went to claims.
    claimed: i64,
}

impl Table {
    fn live(&mut self, key: &V, now: i64) -> Option<&mut Item> {
        self.items.get_mut(&MKey::of(key)).filter(|x| x.there(now))
    }

    fn next_stamp(&mut self) -> i64 {
        self.stamp += 1;
        self.stamp
    }

    /// An entry that left on its own.
    fn left(&mut self, key: MKey, x: Item, why: Why) {
        if x.claim != Claim::No {
            return;
        }
        self.evicted += (why == Why::Evicted) as i64;
        self.ended += (why == Why::Ended) as i64;
        if self.follow {
            self.news |= self.aside.is_empty();
            self.aside.push_back((key, x, why));
        }
    }

    /// Takes one entry out: the first in line that wasn't read.
    fn evict(&mut self, now: i64) {
        let mut chances = self.chances;
        loop {
            let first = self.items.iter().filter(|(_, x)| x.claim == Claim::No);
            let Some(key) = first.min_by_key(|(_, x)| x.stamp).map(|(k, _)| k.clone()) else {
                return;
            };
            let stamp = self.next_stamp();
            let x = self.items.get_mut(&key).expect("it was there");
            let ended = x.ended(now);
            if x.read && chances > 0 && !ended {
                chances -= 1;
                x.read = false;
                x.stamp = stamp;
                continue;
            }
            let x = self.items.remove(&key).expect("it was there");
            self.left(key, x, if ended { Why::Ended } else { Why::Evicted });
            return;
        }
    }

    /// Takes out what has ended.
    fn clean(&mut self, now: i64) -> i64 {
        let over = self.items.iter().filter(|(_, x)| x.ended(now));
        let over: Vec<MKey> = over.map(|(k, _)| k.clone()).collect();
        let before = self.ended;
        for key in over {
            let x = self.items.remove(&key).expect("it was there");
            self.left(key, x, Why::Ended);
        }
        self.ended - before
    }

    fn full(&self, more: i64) -> bool {
        let entries = self.items.values().filter(|x| x.claim == Claim::No);
        self.limit != 0 && entries.count() as i64 + more > self.limit
    }

    fn timed(&self) -> bool {
        self.items.values().any(Item::timed)
    }

    /// Answers the function `name` of runtime/table.c. `args` starts with the
    /// table itself.
    pub fn call(&mut self, name: &str, args: &[V], now: i64) -> V {
        let int = |i: usize| match args[i] {
            V::Int(n) => n,
            V::Bool(b) => b as i64,
            _ => unreachable!("checked: an Int or a Bool"),
        };
        match name {
            // Here a key says itself what it is.
            "bx_table_kind" => V::Unit,
            "bx_table_get" => match self.live(&args[1], now) {
                Some(x) => {
                    x.reads += 1;
                    x.read = true;
                    x.last = now;
                    let v = x.value.clone();
                    self.hits += 1;
                    v
                }
                None => {
                    self.misses += 1;
                    V::None
                }
            },
            "bx_table_peek" => self
                .live(&args[1], now)
                .map_or(V::None, |x| x.value.clone()),
            "bx_table_find" => {
                let quiet = int(2) != 0;
                let found = self.live(&args[1], now).map(|x| {
                    if !quiet {
                        x.reads += 1;
                        x.read = true;
                        x.last = now;
                    }
                    x.found(x.fresh != 0 && now >= x.fresh)
                });
                match (quiet, &found) {
                    (true, _) => {}
                    (false, Some(_)) => self.hits += 1,
                    (false, None) => self.misses += 1,
                }
                found.unwrap_or(V::None)
            }
            "bx_table_version" => V::Int(self.live(&args[1], now).map_or(0, |x| x.version)),
            "bx_table_ends" => V::Int(self.live(&args[1], now).map_or(-2, |x| {
                let until = (x.until != 0).then(|| x.until - now);
                let quiet = (x.idle != 0).then(|| x.last.saturating_add(x.idle) - now);
                until.into_iter().chain(quiet).min().unwrap_or(-1)
            })),
            "bx_table_touch" => {
                let (ms, idle, fresh) = (int(2), int(3), int(4));
                let there = self.live(&args[1], now).is_some();
                let timed = self.timed();
                if let Some(x) = self.live(&args[1], now) {
                    x.until = if ms == 0 { 0 } else { now.saturating_add(ms) };
                    x.idle = idle;
                    x.fresh = if fresh == 0 {
                        0
                    } else {
                        now.saturating_add(fresh)
                    };
                    x.last = now;
                }
                self.news |= !timed && self.timed();
                V::Bool(there)
            }
            "bx_table_follow" => {
                self.follow = true;
                V::Unit
            }
            "bx_table_aside" => V::Int(if self.aside.is_empty() {
                0
            } else {
                self.taken + 1
            }),
            "bx_table_aside_why" => V::Int(match self.aside.front() {
                Some((.., why)) if int(1) == self.taken + 1 => *why as i64,
                _ => Why::Replaced as i64,
            }),
            "bx_table_aside_key" => match self.aside.front() {
                Some((key, ..)) if int(1) == self.taken + 1 => key.value(),
                _ => V::None,
            },
            "bx_table_aside_take" if int(1) == self.taken + 1 => match self.aside.pop_front() {
                Some((_, x, _)) => {
                    self.taken += 1;
                    x.found(false)
                }
                None => V::None,
            },
            "bx_table_aside_take" => V::None,
            "bx_table_has" => V::Bool(self.live(&args[1], now).is_some()),
            "bx_table_put" => {
                let V::Struct(slot) = &args[2] else {
                    unreachable!("checked: a shared.Found")
                };
                let V::Int(was) = &slot[1] else {
                    unreachable!("checked: a shared.Found")
                };
                let (ms, was) = (int(3), *was);
                let key = MKey::of(&args[1]);
                let there = self.items.get(&key);
                let old = there.filter(|x| x.there(now));
                let claim = there.filter(|x| x.claim != Claim::No && x.version == was);
                if was >= 0 && was != old.or(claim).map_or(0, |x| x.version) {
                    return V::Int(0);
                }
                let wanted = claim.is_some_and(|x| x.claim == Claim::Wanted);
                // -1: the ends of the entry it's written over.
                let (until, idle, fresh) = match old {
                    Some(x) if ms < 0 => (x.until, x.idle, x.fresh),
                    _ => (
                        if ms > 0 { now.saturating_add(ms) } else { 0 },
                        int(4),
                        if int(5) == 0 {
                            0
                        } else {
                            now.saturating_add(int(5))
                        },
                    ),
                };
                let why = if old.is_some() {
                    Why::Replaced
                } else {
                    Why::Ended
                };
                // The first in, first out: its place stays.
                // (One that had ended has lost it: this is another entry.)
                let place = old.filter(|_| self.chances == 0);
                let reads = old.map_or(0, |x| x.reads);
                let place = place.map(|x| x.stamp);
                if there.is_none_or(|x| x.claim != Claim::No) {
                    // What has ended makes room first.
                    if self.full(1) {
                        self.clean(now);
                    }
                    while self.full(1) {
                        self.evict(now);
                    }
                }
                let timed = self.timed();
                self.version += 1;
                let stamp = self.next_stamp();
                let gone = self.items.insert(
                    key.clone(),
                    Item {
                        value: slot[0].clone(),
                        version: self.version,
                        until,
                        idle,
                        fresh,
                        last: now,
                        reads,
                        read: false,
                        stamp: place.unwrap_or(stamp),
                        claim: Claim::No,
                    },
                );
                if let Some(x) = gone {
                    self.left(key, x, why);
                }
                self.news |= !timed && self.timed();
                V::Int(if wanted {
                    -1 - self.version
                } else {
                    self.version
                })
            }
            "bx_table_claim" => {
                let V::Struct(slot) = &args[2] else {
                    unreachable!("checked: a shared.Found")
                };
                let key = MKey::of(&args[1]);
                if self.items.get(&key).is_some_and(|x| !x.ended(now)) {
                    return V::Int(0);
                }
                self.version += 1;
                self.claimed += 1;
                let claim = Item {
                    value: slot[0].clone(),
                    version: self.version,
                    // (0 would be "never", and the clock here begins at 0.)
                    until: now.saturating_add(int(3)).max(1),
                    idle: 0,
                    fresh: 0,
                    last: now,
                    reads: 0,
                    read: false,
                    stamp: 0,
                    claim: Claim::Claimed,
                };
                if let Some(x) = self.items.insert(key.clone(), claim) {
                    self.left(key, x, Why::Ended);
                }
                V::Int(self.version)
            }
            "bx_table_claimed" => match self.items.get_mut(&MKey::of(&args[1])) {
                Some(x) if x.claim != Claim::No && !x.ended(now) => {
                    x.claim = Claim::Wanted;
                    x.found(false)
                }
                _ => V::None,
            },
            "bx_table_limit" => {
                (self.limit, self.chances) = (int(1), int(2));
                if self.full(0) {
                    self.clean(now);
                }
                while self.full(0) {
                    self.evict(now);
                }
                V::Unit
            }
            "bx_table_news" => V::Bool(self.alarm || std::mem::take(&mut self.news)),
            "bx_table_alarm" => {
                self.alarm = true;
                V::Unit
            }
            "bx_table_leaving" => {
                let live = self.items.iter().filter(|(_, x)| x.there(now));
                let mut line: Vec<_> = live.collect();
                line.sort_by_key(|(_, x)| (self.chances > 0 && x.read, x.stamp));
                let most = if int(1) == 0 {
                    line.len()
                } else {
                    int(1) as usize
                };
                let first = line.iter().take(most);
                V::List(shared(first.map(|(k, _)| k.value()).collect()))
            }
            // `was` -1: the one that's there; else that version, also when it
            // has ended.
            "bx_table_pull" | "bx_table_forget" => {
                let (key, was) = (MKey::of(&args[1]), int(2));
                let there = self.items.get(&key);
                let goes = there.is_some_and(|x| {
                    if was < 0 {
                        x.there(now)
                    } else {
                        was == x.version
                    }
                });
                // A claim ends too, but wasn't an entry.
                let claim = there.is_some_and(|x| x.claim != Claim::No);
                let x = if goes || (claim && was < 0) {
                    self.items.remove(&key)
                } else {
                    None
                };
                match name {
                    "bx_table_pull" if claim => V::None,
                    "bx_table_pull" => x.map_or(V::None, |x| x.value),
                    _ => V::Bool(goes),
                }
            }
            "bx_table_reads" => {
                let n = self
                    .live(&args[1], now)
                    .map_or(0, |x| std::mem::take(&mut x.reads));
                V::Int(n)
            }
            "bx_table_clean" => {
                if int(1) == 0 {
                    return V::Int(self.clean(now));
                }
                let entries = self.items.values().filter(|x| x.claim == Claim::No);
                let n = entries.count() as i64;
                self.items.clear();
                V::Int(n)
            }
            "bx_table_keys" => {
                let live = self.items.iter().filter(|(_, x)| x.there(now));
                V::List(shared(live.map(|(k, _)| k.value()).collect()))
            }
            "bx_table_count" => V::Int(match int(1) {
                0 => self.items.values().filter(|x| x.there(now)).count() as i64,
                1 => self.hits,
                2 => self.misses,
                3 => self.version - self.claimed,
                7 => self.items.values().filter(|x| x.timed()).count() as i64,
                5 => self.evicted,
                6 => self.ended,
                // The interpreter doesn't count bytes: each entry is one item.
                _ => self.items.len() as i64 * ITEM,
            }),
            _ => unreachable!("shared {name}"),
        }
    }
}
