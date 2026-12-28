//! Shared tables (std/shared.bx) in the interpreter: what runtime/table.c
//! does, with one process running at a time, so no locks and no copies.

use crate::interp::{shared, MKey, V};
use std::collections::BTreeMap;

struct Item {
    value: V,
    version: i64,
    /// ms: when it ends, 0 for never.
    until: i64,
    /// ms without a read after which it ends, 0 for never.
    idle: i64,
    last: i64,
    reads: i64,
}

impl Item {
    fn ended(&self, now: i64) -> bool {
        (self.until != 0 && now >= self.until) || (self.idle != 0 && now - self.last >= self.idle)
    }
}

#[derive(Default)]
pub struct Table {
    items: BTreeMap<MKey, Item>,
    version: i64,
    hits: i64,
    misses: i64,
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
            "bx_table_slot" => self.live(&args[1], now).map_or(V::None, |x| {
                V::Struct(shared(vec![x.value.clone(), V::Int(x.version)]))
            }),
            "bx_table_has" => V::Bool(self.live(&args[1], now).is_some()),
            "bx_table_put" => {
                let V::Struct(slot) = &args[2] else {
                    unreachable!("checked: a shared.Slot")
                };
                let (ms, was) = (int(3), int(5));
                let there = self.live(&args[1], now).map_or(0, |x| x.version);
                if was >= 0 && was != there {
                    return V::Int(0);
                }
                self.version += 1;
                self.items.insert(
                    MKey::of(&args[1]),
                    Item {
                        value: slot[0].clone(),
                        version: self.version,
                        until: if ms == 0 { 0 } else { now + ms },
                        idle: int(4),
                        last: now,
                        reads: 0,
                    },
                );
                V::Int(1)
            }
            "bx_table_pull" => {
                let v = self
                    .live(&args[1], now)
                    .map_or(V::None, |x| x.value.clone());
                self.items.remove(&MKey::of(&args[1]));
                v
            }
            "bx_table_forget" => {
                let was = int(2);
                let goes = self
                    .live(&args[1], now)
                    .is_some_and(|x| was < 0 || was == x.version);
                if goes {
                    self.items.remove(&MKey::of(&args[1]));
                }
                V::Bool(goes)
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
                _ => self.misses,
            }),
            _ => unreachable!("shared {name}"),
        }
    }
}
