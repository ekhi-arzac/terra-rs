//! Session-local sign slots, shared text and section snapshots.
use super::{LoadedWorld, TileBounds, WorldEdits, is_ground_cover, is_solid_floor};
use crate::stations::Cells;
use bytes::BytesMut;
use std::collections::{BTreeMap, BTreeSet};
use terraria_protocol::{Error, Packet, section::SectionObject};
use terraria_world::{Liquid, Sign, Tile, World};

const MAX_SIGNS: i16 = 32000;
// Bound edits replicated into the compressed section as well as the direct response.
const MAX_TEXT_BYTES: usize = 4096;
pub(crate) const BLOCK: u16 = 55;
pub(crate) const ITEM: i16 = 171;

pub(crate) fn break_packet(position: [i16; 2]) -> Packet {
    Packet::TileChange {
        action: 4,
        position,
        value: 0,
        style: 0,
    }
}

fn footprint([x, y]: [i16; 2]) -> impl Iterator<Item = [i16; 2]> {
    (0..2).flat_map(move |dx| {
        (0..2).filter_map(move |dy| Some([x.checked_add(dx)?, y.checked_add(dy)?]))
    })
}

#[derive(Clone, Copy)]
pub(crate) struct SignLayout {
    pub origin: [i16; 2],
    mount: u8,
}

impl SignLayout {
    pub fn placement([x, y]: [i16; 2], style: i16, mount: u8) -> Option<Self> {
        if style != 0 || mount > 4 {
            return None;
        }
        Some(Self {
            origin: [
                x.checked_sub(i16::from(mount == 3))?,
                y.checked_sub(i16::from(mount == 0))?,
            ],
            mount,
        })
    }

    pub fn locate(world: &LoadedWorld, [x, y]: [i16; 2], tile: Tile) -> Option<Self> {
        if tile.block != Some(BLOCK) {
            return None;
        }
        let (fx, fy) = tile.frame?;
        if !(0..180).contains(&fx) || fx % 18 != 0 || !matches!(fy, 0 | 18) {
            return None;
        }
        let layout = Self {
            origin: [x.checked_sub(fx % 36 / 18)?, y.checked_sub(fy / 18)?],
            mount: (fx / 36) as u8,
        };
        layout
            .cells(world)?
            .iter()
            .all(|&(pos, tile)| tile.block == Some(BLOCK) && tile.frame == Some(layout.frame(pos)))
            .then_some(layout)
    }

    pub fn cells(self, world: &LoadedWorld) -> Option<Cells> {
        let cells: Cells = footprint(self.origin)
            .map(|pos| Some((pos, world.tile(pos)?)))
            .collect::<Option<_>>()?;
        (cells.len() == 4).then_some(cells)
    }

    fn frame(self, [x, y]: [i16; 2]) -> (i16, i16) {
        (
            i16::from(self.mount) * 36 + (x - self.origin[0]) * 18,
            (y - self.origin[1]) * 18,
        )
    }

    fn supports(self) -> Option<[[i16; 2]; 2]> {
        let [x, y] = self.origin;
        Some(match self.mount {
            0 => [
                [x, y.checked_add(2)?],
                [x.checked_add(1)?, y.checked_add(2)?],
            ],
            1 => [
                [x, y.checked_sub(1)?],
                [x.checked_add(1)?, y.checked_sub(1)?],
            ],
            2 => [
                [x.checked_sub(1)?, y],
                [x.checked_sub(1)?, y.checked_add(1)?],
            ],
            3 => [
                [x.checked_add(2)?, y],
                [x.checked_add(2)?, y.checked_add(1)?],
            ],
            _ => return None,
        })
    }

    pub fn place(self, world: &LoadedWorld, before: &[([i16; 2], Tile)]) -> Option<Cells> {
        let supported = if self.mount == 4 {
            before.iter().all(|&(_, tile)| tile.wall != 0)
        } else {
            self.supports()?.into_iter().all(|pos| {
                world.tile(pos).is_some_and(|tile| {
                    is_solid_floor(tile) && (self.mount == 0 || tile.block != Some(19))
                })
            })
        };
        (supported
            && before.iter().all(|&(_, tile)| {
                tile.block.is_none_or(is_ground_cover)
                    && !matches!(tile.liquid, Some((Liquid::Lava, _)))
            }))
        .then(|| {
            before
                .iter()
                .map(|&(pos, before)| {
                    let mut tile = LoadedWorld::with_block(before, Some(BLOCK));
                    tile.frame = Some(self.frame(pos));
                    (pos, tile)
                })
                .collect()
        })
    }

    pub fn removal(self, world: &LoadedWorld) -> Option<Cells> {
        Some(
            self.cells(world)?
                .into_iter()
                .map(|(pos, tile)| (pos, LoadedWorld::with_block(tile, None)))
                .collect(),
        )
    }

    pub fn on_support(world: &LoadedWorld, [x, y]: [i16; 2]) -> Vec<Self> {
        let mut seen = BTreeSet::new();
        [
            [x.saturating_sub(1), y],
            [x.saturating_add(1), y],
            [x, y.saturating_sub(1)],
            [x, y.saturating_add(1)],
        ]
        .into_iter()
        .filter_map(|pos| Self::locate(world, pos, world.tile(pos)?))
        .filter(|sign| {
            sign.supports()
                .is_some_and(|support| support.contains(&[x, y]))
                && seen.insert(sign.origin)
        })
        .collect()
    }

    pub fn on_wall(self) -> bool {
        self.mount == 4
    }
}

struct LiveSign {
    object: SectionObject,
    revision: u64,
}

impl LiveSign {
    fn packet(&self, player: u8, flags: u8) -> Packet {
        Packet::SignText {
            index: self.object.index,
            position: self.object.position,
            text: self.object.text.clone(),
            player,
            flags,
        }
    }
}

#[derive(Default)]
pub(super) struct Signs {
    sections: BTreeMap<[u16; 2], Vec<LiveSign>>,
    count: i16,
    free: BTreeSet<i16>,
    removed: BTreeMap<[i16; 2], u64>,
}

impl Signs {
    pub(super) fn load(world: &World) -> Self {
        let mut signs = Self::default();
        for sign in world.signs() {
            let index = signs.count;
            signs.count += 1;
            if let (Ok(x), Ok(y)) = (
                i16::try_from(sign.position.0),
                i16::try_from(sign.position.1),
            ) && (0..world.metadata().width as i16).contains(&x)
                && (0..world.metadata().height as i16).contains(&y)
            {
                signs
                    .sections
                    .entry(LoadedWorld::section_at([x, y]))
                    .or_default()
                    .push(LiveSign {
                        object: SectionObject {
                            index,
                            position: [x, y],
                            text: sign.text.clone(),
                        },
                        revision: 0,
                    });
            }
        }
        signs
    }

    fn get_or_create(&mut self, position: [i16; 2], revision: u64) -> Option<&LiveSign> {
        let section = self
            .sections
            .entry(LoadedWorld::section_at(position))
            .or_default();
        if let Some(index) = section
            .iter()
            .position(|sign| sign.object.position == position)
        {
            return Some(&section[index]);
        }
        let index = if let Some(free) = self.free.pop_first() {
            free
        } else {
            if self.count == MAX_SIGNS {
                return None;
            }
            self.count += 1;
            self.count - 1
        };
        section.push(LiveSign {
            object: SectionObject {
                index,
                position,
                text: String::new(),
            },
            revision,
        });
        section.last()
    }

    fn remove(&mut self, position: [i16; 2], revision: u64) {
        let Some(section) = self.sections.get_mut(&LoadedWorld::section_at(position)) else {
            return;
        };
        section.retain(|sign| {
            if sign.object.position == position {
                self.free.insert(sign.object.index);
                self.removed.insert(position, revision);
                false
            } else {
                true
            }
        });
    }

    pub(super) fn removed_since(
        &self,
        since: u64,
        sent: &BTreeSet<[u16; 2]>,
        out: &mut BytesMut,
    ) -> Result<(), Error> {
        for (&position, &revision) in &self.removed {
            if revision > since
                && footprint(position).any(|pos| sent.contains(&LoadedWorld::section_at(pos)))
            {
                out.extend_from_slice(&break_packet(position).encode()?);
            }
        }
        Ok(())
    }

    pub(super) fn snapshot(&self, index: [u16; 2]) -> Vec<SectionObject> {
        let mut objects: Vec<_> = self
            .sections
            .get(&index)
            .into_iter()
            .flatten()
            .map(|sign| sign.object.clone())
            .collect();
        objects.sort_by_key(|sign| (sign.position[1], sign.position[0]));
        objects
    }

    pub(super) fn catch_up(
        &self,
        since: u64,
        sent: &BTreeSet<[u16; 2]>,
        out: &mut BytesMut,
    ) -> Result<(), Error> {
        for sign in sent
            .iter()
            .filter_map(|index| self.sections.get(index))
            .flatten()
            .filter(|sign| sign.revision > since)
        {
            out.extend_from_slice(&sign.packet(255, 1).encode()?);
        }
        Ok(())
    }

    pub(super) fn changes(&self, since: u64) -> BTreeMap<(i32, i32), Option<Sign>> {
        let mut changes: BTreeMap<_, _> = self
            .removed
            .iter()
            .filter(|(_, revision)| **revision > since)
            .map(|(&[x, y], _)| ((i32::from(x), i32::from(y)), None))
            .collect();
        changes.extend(
            self.sections
                .values()
                .flatten()
                .filter(|sign| sign.revision > since)
                .map(|sign| {
                    let [x, y] = sign.object.position.map(i32::from);
                    (
                        (x, y),
                        Some(Sign {
                            position: (x, y),
                            text: sign.object.text.clone(),
                        }),
                    )
                }),
        );
        changes
    }
}

impl LoadedWorld {
    pub(crate) fn remove_signs(
        &self,
        positions: &[[i16; 2]],
        tiles: &[([i16; 2], Tile)],
        bounds: TileBounds,
    ) {
        let mut edits = self.edits.write().unwrap();
        let revision = edits.revision + 1;
        for &position in positions {
            edits.signs.remove(position, revision);
        }
        Self::record_tiles(&mut edits, tiles, Some(bounds));
    }

    fn sign_anchor(&self, [x, y]: [i16; 2], edits: &WorldEdits) -> Option<[i16; 2]> {
        let tile = self.tile_at([x, y], edits)?;
        let kind = tile.block?;
        if !matches!(kind, 55 | 85 | 425 | 573) {
            return None;
        }
        let (frame_x, frame_y) = tile.frame?;
        let anchor = [
            x.checked_sub((frame_x / 18) % 2)?,
            y.checked_sub(frame_y / 18)?,
        ];
        let top = self.tile_at(anchor, edits)?;
        (top.block == Some(kind) && top.frame.is_some_and(|(fx, fy)| fx % 36 == 0 && fy == 0))
            .then_some(anchor)
    }

    pub(crate) fn open_sign(&self, clicked: [i16; 2], slot: u8) -> Option<Packet> {
        let mut edits = self.edits.write().unwrap();
        let position = self.sign_anchor(clicked, &edits)?;
        let revision = edits.revision + 1;
        let sign = edits.signs.get_or_create(position, revision)?;
        let created = sign.revision == revision;
        let packet = sign.packet(slot, 0);
        if created {
            edits.revision = revision;
            edits.content_revision = revision;
        }
        Some(packet)
    }

    pub(crate) fn edit_sign(
        &self,
        position: [i16; 2],
        index: i16,
        text: String,
        slot: u8,
    ) -> Option<(Packet, bool)> {
        let mut edits = self.edits.write().unwrap();
        if self.sign_anchor(position, &edits)? != position {
            return None;
        }
        let revision = edits.revision + 1;
        let sign = edits
            .signs
            .sections
            .get_mut(&Self::section_at(position))?
            .iter_mut()
            .find(|sign| sign.object.position == position)?;
        if sign.object.index != index || text.len() > MAX_TEXT_BYTES {
            return Some((sign.packet(slot, 1), false));
        }
        if sign.object.text == text {
            return None;
        }
        sign.object.text = text;
        sign.revision = revision;
        let packet = sign.packet(slot, 0);
        edits.revision = revision;
        edits.content_revision = revision;
        Some((packet, true))
    }
}
