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
}

impl Item {
    fn ended(&self, now: i64) -> bool {
        (self.until != 0 && now >= self.until) || (self.idle != 0 && now - self.last >= self.idle)
    }

    /// shared.Slot: the value and its version, below 0 when it's old.
    fn found(&self, old: bool) -> V {
        V::Struct(shared(vec![
            self.value.clone(),
            V::Int(if old { -self.version } else { self.version }),
        ]))
    }
}

#[derive(Default)]
pub struct Table {
    items: BTreeMap<MKey, Item>,
    version: i64,
    hits: i64,
    misses: i64,
    /// After `follow`: what writes took out, and whether it had ended.
    follow: bool,
    aside: VecDeque<(MKey, Item, bool)>,
    /// So many were taken from `aside`: its first one is the next.
    taken: i64,
}

impl Table {
    fn live(&mut self, key: &V, now: i64) -> Option<&mut Item> {
        self.items.get_mut(&MKey::of(key)).filter(|x| !x.ended(now))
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
                let quiet = (x.idle != 0).then(|| x.last + x.idle - now);
                until.into_iter().chain(quiet).min().unwrap_or(-1)
            })),
            "bx_table_touch" => {
                let (ms, idle, fresh) = (int(2), int(3), int(4));
                let x = self.live(&args[1], now);
                let there = x.is_some();
                if let Some(x) = x {
                    x.until = if ms == 0 { 0 } else { now + ms };
                    x.idle = idle;
                    x.fresh = if fresh == 0 { 0 } else { now + fresh };
                    x.last = now;
                }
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
            "bx_table_aside_key" => match self.aside.front() {
                Some((key, ..)) if int(1) == self.taken + 1 => key.value(),
                _ => V::None,
            },
            "bx_table_aside_take" if int(1) == self.taken + 1 => match self.aside.pop_front() {
                Some((_, x, ended)) => {
                    self.taken += 1;
                    x.found(ended)
                }
                None => V::None,
            },
            "bx_table_aside_take" => V::None,
            "bx_table_has" => V::Bool(self.live(&args[1], now).is_some()),
            "bx_table_put" => {
                let V::Struct(slot) = &args[2] else {
                    unreachable!("checked: a shared.Slot")
                };
                let V::Int(was) = &slot[1] else {
                    unreachable!("checked: a shared.Slot")
                };
                let (ms, was) = (int(3), *was);
                let old = self.live(&args[1], now);
                if was >= 0 && was != old.as_ref().map_or(0, |x| x.version) {
                    return V::Int(0);
                }
                // -1: the ends of the entry it's written over.
                let (until, idle, fresh) = match old {
                    Some(x) if ms < 0 => (x.until, x.idle, x.fresh),
                    _ => (
                        if ms > 0 { now + ms } else { 0 },
                        int(4),
                        if int(5) == 0 { 0 } else { now + int(5) },
                    ),
                };
                self.version += 1;
                let gone = self.items.insert(
                    MKey::of(&args[1]),
                    Item {
                        value: slot[0].clone(),
                        version: self.version,
                        until,
                        idle,
                        fresh,
                        last: now,
                        reads: 0,
                    },
                );
                if let (true, Some(x)) = (self.follow, gone) {
                    let ended = x.ended(now);
                    self.aside.push_back((MKey::of(&args[1]), x, ended));
                }
                V::Int(self.version)
            }
            // `was` -1: the one that's there; else that version, also when it
            // has ended.
            "bx_table_pull" | "bx_table_forget" => {
                let (key, was) = (MKey::of(&args[1]), int(2));
                let goes = self.items.get(&key).is_some_and(|x| {
                    if was < 0 {
                        !x.ended(now)
                    } else {
                        was == x.version
                    }
                });
                let x = if goes { self.items.remove(&key) } else { None };
                match name {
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
                let (before, all) = (self.items.len(), int(1) != 0);
                self.items.retain(|_, x| !all && !x.ended(now));
                V::Int((before - self.items.len()) as i64)
            }
            "bx_table_keys" => {
                let live = self.items.iter().filter(|(_, x)| !x.ended(now));
                V::List(shared(live.map(|(k, _)| k.value()).collect()))
            }
            "bx_table_count" => V::Int(match int(1) {
                0 => self.items.values().filter(|x| !x.ended(now)).count() as i64,
                1 => self.hits,
                2 => self.misses,
                3 => self.version,
                // The interpreter doesn't count bytes: each entry is one item.
                _ => self.items.len() as i64 * ITEM,
            }),
            _ => unreachable!("shared {name}"),
        }
    }
}
