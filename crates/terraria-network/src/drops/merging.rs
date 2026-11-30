//! Passive transfers between unreserved, compatible stacks.
use super::{Drops, UNOWNED, deadline};
use crate::item_rules::stack_limit;
use std::{collections::HashMap, time::Instant};
use terraria_protocol::{DroppedItem, Packet};

const MERGE_DISTANCE: f32 = 30.;

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct MergeCell {
    item: i16,
    prefix: u8,
    shimmered: bool,
    position: [i32; 2],
}

impl MergeCell {
    fn for_item(item: DroppedItem) -> Self {
        Self {
            item: item.item,
            prefix: item.prefix,
            shimmered: item.shimmer.is_some_and(|(shimmered, _)| shimmered),
            position: item.position.map(|p| (p / MERGE_DISTANCE).floor() as i32),
        }
    }
}

fn mix(current: f32, source: f32, weight: f64) -> f32 {
    let current = f64::from(current);
    (current + (f64::from(source) - current) * weight) as f32
}

impl Drops {
    pub(super) fn merge_nearby(&mut self) -> Vec<Packet> {
        if self.active.len() < 2 {
            return Vec::new();
        }
        let mut cells = HashMap::<MergeCell, Vec<i16>>::new();
        let mut slots = Vec::new();
        for (&slot, entry) in &self.active {
            if entry.player == UNOWNED
                && let Some(limit) = stack_limit(entry.item.item)
                && !entry.item.shimmer.is_some_and(|(_, time)| time > 0.)
            {
                cells
                    .entry(MergeCell::for_item(entry.item))
                    .or_default()
                    .push(slot);
                if entry.item.stack < limit {
                    slots.push((slot, limit));
                }
            }
        }

        let mut updates = Vec::new();
        for (slot, limit) in slots {
            let Some(entry) = self.active.get(&slot) else {
                continue;
            };
            let mut target = entry.item;
            let mut after = slot;
            // Only later slots can donate. They retain their original positions until
            // their own turn, so only the receiver's search needs to follow its new position.
            while target.stack < limit {
                let Some(source) = self.donor(&cells, target, after) else {
                    break;
                };
                let transferred = source.stack.min(limit - target.stack);
                target.stack += transferred;
                let weight = f64::from(transferred) / f64::from(target.stack);
                for axis in 0..2 {
                    target.position[axis] =
                        mix(target.position[axis], source.position[axis], weight);
                    target.velocity[axis] =
                        mix(target.velocity[axis], source.velocity[axis], weight);
                }
                if let Some(entry) = self.active.get_mut(&slot) {
                    entry.item = target;
                    entry.resting_revision = None;
                }
                updates.push(Packet::DroppedItem(target));

                let remaining = source.stack - transferred;
                if remaining == 0 {
                    self.active.remove(&source.slot);
                    self.retired
                        .insert(source.slot, deadline(Instant::now(), 15));
                    updates.push(Packet::RemoveItem(source.slot));
                } else if let Some(entry) = self.active.get_mut(&source.slot) {
                    entry.item.stack = remaining;
                    updates.push(Packet::DroppedItem(entry.item));
                }
                after = source.slot;
            }
        }
        updates
    }

    fn donor(
        &self,
        cells: &HashMap<MergeCell, Vec<i16>>,
        target: DroppedItem,
        after: i16,
    ) -> Option<DroppedItem> {
        let center = MergeCell::for_item(target);
        let [x, y] = center.position;
        (x.saturating_sub(1)..=x.saturating_add(1))
            .flat_map(|x| (y.saturating_sub(1)..=y.saturating_add(1)).map(move |y| [x, y]))
            .filter_map(|position| cells.get(&MergeCell { position, ..center }))
            .flatten()
            .filter(|&&slot| slot > after)
            .filter_map(|slot| self.active.get(slot))
            .filter(|entry| {
                let [x, y] = entry.item.position;
                (target.position[0] - x).abs() + (target.position[1] - y).abs() <= MERGE_DISTANCE
            })
            .min_by_key(|entry| entry.item.slot)
            .map(|entry| entry.item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use terraria_protocol::NEW_ITEM;

    #[test]
    fn a_moving_receiver_searches_new_cells_in_slot_order() {
        let mut drops = Drops::default();
        let template = DroppedItem {
            slot: NEW_ITEM,
            item: 3,
            stack: 1,
            position: [29., 80.],
            velocity: [0.; 2],
            prefix: 0,
            ownership: 0,
            shimmer: None,
            enemy_delay: None,
        };
        for item in [
            template,
            DroppedItem {
                stack: 9,
                position: [59., 80.],
                ..template
            },
            DroppedItem {
                stack: 10,
                position: [86., 80.],
                ..template
            },
            DroppedItem {
                prefix: 1,
                position: [70., 80.],
                ..template
            },
            DroppedItem {
                ownership: 1,
                position: [70., 80.],
                ..template
            },
            DroppedItem {
                shimmer: Some((true, 0.)),
                position: [70., 80.],
                ..template
            },
        ] {
            assert!(drops.apply(0, item).is_some());
        }
        let updates = drops.merge_nearby();
        let first = DroppedItem {
            slot: 0,
            stack: 10,
            position: [56., 80.],
            ..template
        };
        let last = DroppedItem {
            stack: 20,
            position: [71., 80.],
            ..first
        };
        assert_eq!(
            updates,
            [
                Packet::DroppedItem(first),
                Packet::RemoveItem(1),
                Packet::DroppedItem(last),
                Packet::RemoveItem(2)
            ]
        );
        assert_eq!(
            drops.active.keys().copied().collect::<Vec<_>>(),
            [0, 3, 4, 5]
        );
        assert!(drops.retired.contains_key(&1) && drops.retired.contains_key(&2));
        assert!(drops.merge_nearby().is_empty());
    }
}
