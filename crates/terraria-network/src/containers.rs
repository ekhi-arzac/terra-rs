//! Container layouts and stable session indices for shared storage.
mod crafting;
mod quick_stack;
use crate::terrain::LoadedWorld;
use bytes::BytesMut;
pub(super) use quick_stack::StackChanges;
use std::collections::{BTreeMap, BTreeSet};
use terraria_protocol::{Error, Packet, section::SectionObject};
use terraria_world::{Chest, ChestStack, StoredItem, World};

#[derive(Default)]
pub(super) struct Containers {
    entries: BTreeMap<i16, Chest>,
    positions: BTreeMap<[i16; 2], i16>,
    sections: BTreeMap<[u16; 2], BTreeSet<i16>>,
    dirty: BTreeMap<(i32, i32), u64>,
    removals: BTreeMap<([i16; 2], i16), (u64, u8)>,
}

impl Containers {
    pub fn load(source: &World) -> Self {
        let mut result = Self::default();
        for (id, chest) in source.chests().iter().enumerate() {
            let id = id as i16;
            let (x, y) = chest.position;
            if (0..source.metadata().width as i32).contains(&x)
                && (0..source.metadata().height as i32).contains(&y)
            {
                let pos = [x as i16, y as i16];
                result.positions.entry(pos).or_insert(id);
                result
                    .sections
                    .entry(LoadedWorld::section_at(pos))
                    .or_default()
                    .insert(id);
            }
            result.entries.insert(id, chest.clone());
        }
        result
    }
    pub fn create(&mut self, pos: [i16; 2], rev: u64) -> Option<i16> {
        if self.at(pos).is_some() {
            return None;
        }
        let id = (0..8000).find(|i| !self.entries.contains_key(i))?;
        let position = (i32::from(pos[0]), i32::from(pos[1]));
        self.entries.insert(
            id,
            Chest {
                position,
                name: String::new(),
                capacity: 40,
                items: vec![],
            },
        );
        self.positions.insert(pos, id);
        self.sections
            .entry(LoadedWorld::section_at(pos))
            .or_default()
            .insert(id);
        self.dirty.insert(position, rev);
        Some(id)
    }
    pub fn remove_empty(&mut self, pos: [i16; 2], rev: u64, action: u8) -> Option<i16> {
        let id = self.at(pos)?;
        if !self.entries.get(&id)?.items.is_empty() {
            return None;
        }
        let chest = self.entries.remove(&id)?;
        self.positions.remove(&pos);
        if let Some(ids) = self.sections.get_mut(&LoadedWorld::section_at(pos)) {
            ids.remove(&id);
        }
        self.dirty.insert(chest.position, rev);
        self.removals.insert((pos, id), (rev, action));
        Some(id)
    }
    pub fn removed_since(
        &self,
        since: u64,
        sent: &BTreeSet<[u16; 2]>,
        out: &mut BytesMut,
    ) -> Result<(), Error> {
        for (&(pos, id), &(revision, action)) in &self.removals {
            if revision > since && sent.contains(&LoadedWorld::section_at(pos)) {
                out.extend_from_slice(
                    &Packet::ChestUpdate {
                        action,
                        position: pos,
                        style: 0,
                        chest: id,
                    }
                    .encode()?,
                );
            }
        }
        Ok(())
    }

    pub fn at(&self, pos: [i16; 2]) -> Option<i16> {
        self.positions.get(&pos).copied()
    }
    pub fn position(&self, id: i16) -> Option<[i16; 2]> {
        let (x, y) = self.entries.get(&id)?.position;
        Some([x as i16, y as i16])
    }
    pub fn name(&self, id: i16) -> Option<Packet> {
        let chest = self.entries.get(&id)?;
        Some(Packet::ChestName {
            chest: id,
            position: self.position(id)?,
            name: chest.name.clone(),
        })
    }
    pub fn rename(&mut self, id: i16, name: String, rev: u64) -> Option<Packet> {
        let chest = self.entries.get_mut(&id)?;
        chest.name = name;
        self.dirty.insert(chest.position, rev);
        self.name(id)
    }
    pub fn edit_slot(&mut self, id: i16, slot: u8, value: ChestStack, rev: u64) -> bool {
        let Some(chest) = self.entries.get_mut(&id) else {
            return false;
        };
        let slot = u32::from(slot);
        if slot >= chest.capacity {
            return false;
        }
        let item = StoredItem {
            slot,
            stack: value.stack,
            prefix: value.prefix,
            item_type: i32::from(value.item),
        };
        match (
            chest.items.binary_search_by_key(&slot, |i| i.slot),
            value.stack > 0,
        ) {
            (Ok(i), true) => chest.items[i] = item,
            (Ok(i), false) => {
                chest.items.remove(i);
            }
            (Err(i), true) => chest.items.insert(i, item),
            (Err(_), false) => {}
        }
        self.dirty.insert(chest.position, rev);
        true
    }
    pub fn changes(&self, since: u64) -> BTreeMap<(i32, i32), Option<Chest>> {
        self.dirty
            .iter()
            .filter(|(_, rev)| **rev > since)
            .map(|(&(x, y), _)| {
                let chest = self
                    .at([x as i16, y as i16])
                    .and_then(|id| self.entries.get(&id))
                    .cloned();
                ((x, y), chest)
            })
            .collect()
    }
    pub fn write_contents(&self, id: i16, batch: &mut BytesMut) -> Result<(), Error> {
        let chest = self
            .entries
            .get(&id)
            .ok_or(Error::Invalid("unknown chest"))?;
        if chest.capacity > 256 {
            return Err(Error::Invalid("chest capacity"));
        }
        batch.extend_from_slice(
            &Packet::ChestSize {
                index: id,
                capacity: chest.capacity as i16,
            }
            .encode()?,
        );
        let mut items = chest.items.iter().peekable();
        for slot in 0..chest.capacity {
            let item = items.next_if(|i| i.slot == slot);
            batch.extend_from_slice(
                &Packet::ChestItem {
                    chest: id,
                    slot: slot as u8,
                    stack: item.map_or(0, |v| v.stack),
                    prefix: item.map_or(0, |v| v.prefix),
                    item: item
                        .map_or(Ok(0), |v| i16::try_from(v.item_type))
                        .map_err(|_| Error::Invalid("chest item type"))?,
                }
                .encode()?,
            );
        }
        Ok(())
    }
    pub fn section_snapshot(
        &self,
        section: [u16; 2],
        batch: &mut BytesMut,
    ) -> Result<Vec<SectionObject>, Error> {
        let mut objects = Vec::new();
        for &id in self.sections.get(&section).into_iter().flatten() {
            let chest = &self.entries[&id];
            let (x, y) = chest.position;
            objects.push(SectionObject {
                index: id,
                position: [x as i16, y as i16],
                text: chest.name.clone(),
            });
            self.write_contents(id, batch)?;
        }
        objects.sort_by_key(|o| (o.position[1], o.position[0]));
        Ok(objects)
    }
    pub fn catch_up(
        &self,
        since: u64,
        sent: &BTreeSet<[u16; 2]>,
        out: &mut BytesMut,
    ) -> Result<(), Error> {
        for (&(x, y), &rev) in &self.dirty {
            let pos = [x as i16, y as i16];
            if rev > since
                && sent.contains(&LoadedWorld::section_at(pos))
                && let Some(id) = self.at(pos)
            {
                if let Some(name) = self.name(id) {
                    out.extend_from_slice(&name.encode()?);
                }
                self.write_contents(id, out)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ContainerKind {
    Chest,
    Dresser,
    ExtendedChest,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ContainerLayout {
    pub kind: ContainerKind,
    pub style: i16,
    pub origin: [i16; 2],
}

// Item IDs returned by the release-329 container drop lookups, in frame order.
const CHESTS: [i16; 52] = [
    48, 306, 306, 328, 328, 343, 348, 625, 626, 627, 680, 681, 831, 838, 914, 952, 1142, 1298,
    1528, 1529, 1530, 1531, 1532, 1528, 1529, 1530, 1531, 1532, 2230, 2249, 2250, 2526, 2544, 2559,
    2574, 2612, 2612, 2613, 2613, 2614, 2614, 2615, 2616, 2617, 2618, 2619, 2620, 2748, 2814, 3180,
    3125, 3181,
];
const EXTENDED_CHESTS: [i16; 38] = [
    3884, 3885, 3939, 3965, 3988, 4153, 4174, 4195, 4216, 4265, 4267, 4574, 4712, 4712, 5156, 5177,
    5198, 5556, 5609, 5697, 5720, 5745, 5763, 5784, 5805, 5826, 5846, 5865, 5886, 5905, 5939, 5962,
    5982, 6005, 6028, 6051, 6074, 6118,
];
const DRESSERS: [i16; 65] = [
    334, 647, 648, 649, 918, 2386, 2387, 2388, 2389, 2390, 2391, 2392, 2393, 2394, 2395, 2396,
    2529, 2545, 2562, 2577, 2637, 2638, 2639, 2640, 2816, 3132, 3134, 3133, 3911, 3912, 3913, 3914,
    3934, 3968, 4148, 4169, 4190, 4211, 4301, 4569, 5151, 5172, 5193, 5551, 5604, 5692, 5715, 5741,
    5766, 5787, 5808, 5829, 5848, 5868, 5888, 5908, 5942, 5965, 5985, 6008, 6031, 6054, 6077, 6099,
    6121,
];

impl ContainerKind {
    pub fn for_action(action: u8) -> Option<Self> {
        match action {
            0 | 1 => Some(Self::Chest),
            2 | 3 => Some(Self::Dresser),
            4 | 5 => Some(Self::ExtendedChest),
            _ => None,
        }
    }

    pub fn removal_action(self) -> u8 {
        match self {
            Self::Chest => 1,
            Self::Dresser => 3,
            Self::ExtendedChest => 5,
        }
    }

    pub fn block(self) -> u16 {
        match self {
            Self::Chest => 21,
            Self::Dresser => 88,
            Self::ExtendedChest => 467,
        }
    }

    fn width(self) -> i16 {
        if self == Self::Dresser { 3 } else { 2 }
    }

    // Unlocked style, locked style, and whether the saved Plantera flag is required.
    fn lock_styles(self) -> &'static [(i16, i16, bool)] {
        match self {
            Self::Chest => &[
                (1, 2, false),
                (3, 4, false),
                (18, 23, true),
                (19, 24, true),
                (20, 25, true),
                (21, 26, true),
                (22, 27, true),
                (35, 36, false),
                (37, 38, false),
                (39, 40, false),
            ],
            Self::ExtendedChest => &[(12, 13, true)],
            Self::Dresser => &[],
        }
    }

    pub fn drop_item(self, style: i16) -> Option<i16> {
        let items: &[i16] = match self {
            Self::Chest => &CHESTS,
            Self::Dresser => &DRESSERS,
            Self::ExtendedChest => &EXTENDED_CHESTS,
        };
        items.get(usize::try_from(style).ok()?).copied()
    }
}

impl ContainerLayout {
    pub fn placement(kind: ContainerKind, [x, y]: [i16; 2], style: i16) -> Option<Self> {
        kind.drop_item(style)?;
        let layout = Self {
            kind,
            style,
            origin: [
                x.checked_sub(i16::from(kind == ContainerKind::Dresser))?,
                y.checked_sub(1)?,
            ],
        };
        (!layout.locked()).then_some(layout)
    }

    pub fn locate(world: &LoadedWorld, hit: [i16; 2]) -> Option<Self> {
        Self::from_tile(hit, world.tile(hit)?)
    }

    pub fn from_tile(hit: [i16; 2], tile: terraria_world::Tile) -> Option<Self> {
        let kind = match tile.block? {
            21 => ContainerKind::Chest,
            88 => ContainerKind::Dresser,
            467 => ContainerKind::ExtendedChest,
            _ => return None,
        };
        let (x, y) = tile.frame?;
        if x < 0 || x % 18 != 0 || !matches!(y, 0 | 18) {
            return None;
        }
        let column = x / 18;
        Some(Self {
            kind,
            style: column / kind.width(),
            origin: [
                hit[0].checked_sub(column % kind.width())?,
                hit[1].checked_sub(y / 18)?,
            ],
        })
    }

    pub fn cells(self, world: &LoadedWorld) -> Option<crate::stations::Cells> {
        let mut cells = Vec::with_capacity((self.kind.width() * 2) as usize);
        for dx in 0..self.kind.width() {
            for dy in 0..2 {
                let pos = [
                    self.origin[0].checked_add(dx)?,
                    self.origin[1].checked_add(dy)?,
                ];
                cells.push((pos, world.tile(pos)?));
            }
        }
        Some(cells)
    }

    pub fn frame(self, cell: [i16; 2]) -> (i16, i16) {
        (
            (self.style * self.kind.width() + (cell[0] - self.origin[0])) * 18,
            (cell[1] - self.origin[1]) * 18,
        )
    }

    pub fn locked(self) -> bool {
        self.kind
            .lock_styles()
            .iter()
            .any(|&(_, locked, _)| locked == self.style)
    }

    pub fn lock_transition(self, locked: bool, defeated_plantera: bool) -> Option<Self> {
        self.kind
            .lock_styles()
            .iter()
            .find_map(|&(open, closed, requires_plantera)| {
                let (current, next) = if locked {
                    (open, closed)
                } else {
                    (closed, open)
                };
                (self.style == current && (!requires_plantera || defeated_plantera)).then_some(
                    Self {
                        style: next,
                        ..self
                    },
                )
            })
    }

    pub fn above_floor(world: &LoadedWorld, [x, y]: [i16; 2]) -> bool {
        y.checked_sub(1)
            .and_then(|row| Self::locate(world, [x, row]))
            .is_some_and(|layout| {
                i32::from(layout.origin[1]) + 2 == i32::from(y)
                    && world.chest_at(layout.origin).is_some()
            })
    }
}
