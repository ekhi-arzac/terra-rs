//! Move inventory stacks into matching saved containers under the world edit lock.
use super::{BTreeMap, BTreeSet, Chest, ChestStack, Containers, LoadedWorld};
use terraria_protocol::Equipment;

const RANGE: f32 = 600.;

#[derive(Default)]
pub(crate) struct StackChanges {
    pub chests: BTreeMap<(i16, u8), ChestStack>,
    pub blocked: Vec<u16>,
}

impl Containers {
    pub(crate) fn nearby(
        &self,
        player: [f32; 2],
        sections: &BTreeSet<[u16; 2]>,
    ) -> Vec<(i16, [i16; 2])> {
        let indices = |delta: f32| {
            LoadedWorld::section_at(player.map(|coord| ((coord + delta).max(0.) / 16.) as i16))
        };
        let [start_x, start_y] = indices(-RANGE - 16.);
        let [end_x, end_y] = indices(RANGE);
        let mut chests = BTreeMap::new();
        for x in start_x..=end_x {
            for y in start_y..=end_y {
                let index = [x, y];
                if !sections.contains(&index) {
                    continue;
                }
                for &id in self.sections.get(&index).into_iter().flatten() {
                    let chest = &self.entries[&id];
                    let (x, y) = chest.position;
                    let dx = (x as f32 * 16. + 16.) - player[0];
                    let dy = (y as f32 * 16. + 16.) - player[1];
                    if chest.capacity <= 256
                        && !chest.items.is_empty()
                        && dx * dx + dy * dy <= RANGE * RANGE
                    {
                        chests.insert(id, [x as i16, y as i16]);
                    }
                }
            }
        }
        chests.into_iter().collect()
    }

    pub(crate) fn quick_stack(
        &mut self,
        destinations: &[(i16, bool)],
        source: &mut [Equipment],
        revision: u64,
    ) -> StackChanges {
        let mut changes = StackChanges::default();
        let mut blocked_chests = BTreeSet::new();
        for item in source {
            if item.stack == 0 || item.flags & 1 != 0 || (71..=74).contains(&item.item) {
                continue;
            }
            let limit = stack_limit(item.item);
            if limit.is_some_and(|max| item.stack > max) {
                continue;
            }
            let mut empty = None;
            let mut blocked = Vec::new();
            for &(id, unavailable) in destinations {
                let chest = self.entries.get_mut(&id).expect("candidate chest");
                if !chest
                    .items
                    .iter()
                    .any(|stored| stored.item_type == i32::from(item.item))
                {
                    continue;
                }
                if unavailable {
                    blocked.push(id as u16);
                    continue;
                }
                if let Some(limit) = limit {
                    for stored in &mut chest.items {
                        if stored.item_type != i32::from(item.item) || stored.prefix != item.prefix
                        {
                            continue;
                        }
                        let amount = (limit - stored.stack).max(0).min(item.stack);
                        if amount == 0 {
                            continue;
                        }
                        stored.stack += amount;
                        item.stack -= amount;
                        changes.chests.insert(
                            (id, stored.slot as u8),
                            ChestStack {
                                stack: stored.stack,
                                prefix: item.prefix,
                                item: item.item,
                            },
                        );
                        self.dirty.insert(chest.position, revision);
                    }
                }
                if item.stack == 0 {
                    break;
                }
                if empty.is_none() {
                    empty = empty_slot(chest).map(|slot| (id, slot));
                }
            }
            if item.stack == 0 {
                continue;
            }
            if let Some((id, slot)) = empty {
                let stack = ChestStack {
                    stack: item.stack,
                    prefix: item.prefix,
                    item: item.item,
                };
                if self.edit_slot(id, slot, stack, revision) {
                    changes.chests.insert((id, slot), stack);
                    item.stack = 0;
                }
            } else if !blocked.is_empty() {
                item.flags |= 2;
                blocked_chests.extend(blocked);
            }
        }
        changes.blocked = blocked_chests.into_iter().collect();
        changes
    }
}

fn empty_slot(chest: &Chest) -> Option<u8> {
    let next = (0..chest.capacity)
        .zip(
            chest
                .items
                .iter()
                .map(|item| item.slot)
                .chain(std::iter::once(chest.capacity)),
        )
        .find_map(|(slot, occupied)| (slot < occupied).then_some(slot))?;
    u8::try_from(next).ok()
}

fn stack_limit(item: i16) -> Option<i16> {
    // Common mining and construction resources use the default stack limit.
    matches!(item, 2 | 3 | 9 | 11..=14 | 133 | 176 | 530 | 538 | 664 | 699..=702 | 849)
        .then_some(9999)
}
