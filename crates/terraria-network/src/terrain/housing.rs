use super::{LoadedWorld, TileBounds, WorldEdits, is_solid_floor};
use crate::residents::Resident;
use bytes::BytesMut;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use terraria_protocol::{Error, Packet};
use terraria_world::{SavedTownHome, Tile, World};

#[derive(Default)]
pub(super) struct Housing {
    homes: BTreeMap<u8, Home>,
    pending: BTreeSet<u8>,
}

struct Home {
    editable: bool,
    saved: SavedTownHome,
    revision: u64,
    room: Option<TileBounds>,
}

impl Housing {
    pub(super) fn load(source: &World, residents: &[Resident]) -> Self {
        let homes = residents
            .iter()
            .map(|resident| {
                let saved = resident.home;
                let editable = !matches!(resident.sync.kind, 37 | 368 | 453);
                let room = if editable && !saved.homeless {
                    let [x, y] = saved.position.map(|axis| axis as i16);
                    inspect([x, y.saturating_sub(2)], |[x, y]| {
                        source
                            .tile(u32::try_from(x).ok()?, u32::try_from(y).ok()?)
                            .ok()
                    })
                    .map(|room| room.bounds)
                } else {
                    None
                };
                (
                    resident.sync.slot,
                    Home {
                        editable,
                        saved,
                        revision: 0,
                        room,
                    },
                )
            })
            .collect();
        Self {
            homes,
            pending: BTreeSet::new(),
        }
    }

    pub(super) fn edits(&self, since: u64) -> Option<BTreeMap<u8, SavedTownHome>> {
        let edits: BTreeMap<_, _> = self
            .homes
            .iter()
            .filter(|(_, home)| home.revision > since)
            .map(|(&slot, home)| (slot, home.saved))
            .collect();
        (!edits.is_empty()).then_some(edits)
    }

    fn packet(slot: u8, saved: SavedTownHome) -> Packet {
        Packet::NpcHome {
            slot: slot.into(),
            position: saved.position.map(|axis| axis as i16),
            state: if saved.homeless {
                1
            } else if saved.assignment.is_some() {
                2
            } else {
                0
            },
        }
    }
}

impl LoadedWorld {
    pub(crate) fn append_housing(&self, out: &mut BytesMut) -> Result<(), Error> {
        for (&slot, home) in &self.edits.read().unwrap().housing.homes {
            out.extend_from_slice(&Housing::packet(slot, home.saved).encode()?);
        }
        Ok(())
    }

    pub(crate) fn drain_housing_updates(&self) -> Result<BytesMut, Error> {
        let mut edits = self.edits.write().unwrap();
        let mut updates = BytesMut::new();
        for slot in std::mem::take(&mut edits.housing.pending) {
            updates.extend_from_slice(
                &Housing::packet(slot, edits.housing.homes[&slot].saved).encode()?,
            );
        }
        Ok(updates)
    }

    pub(crate) fn change_home(&self, slot: i16, position: [i16; 2], evict: bool) -> Option<Packet> {
        let slot = u8::try_from(slot).ok()?;
        let mut edits = self.edits.write().unwrap();
        let home = edits.housing.homes.get(&slot)?;
        if !home.editable {
            return None;
        }
        let (saved, room) = if evict {
            (
                SavedTownHome {
                    homeless: true,
                    assignment: None,
                    ..home.saved
                },
                None,
            )
        } else {
            let room = inspect(position, |point| self.tile_at(point, &edits))?;
            if edits.housing.homes.iter().any(|(&other, home)| {
                let occupied = home
                    .saved
                    .assignment
                    .or_else(|| (!home.saved.homeless).then_some(home.saved.position));
                other != slot
                    && occupied
                        .is_some_and(|point| room.bounds.contains(point.map(|axis| axis as i16)))
            }) {
                return None;
            }
            let position = room.home.map(i32::from);
            (
                SavedTownHome {
                    position,
                    homeless: false,
                    assignment: Some(position),
                },
                Some(room.bounds),
            )
        };
        if saved == home.saved {
            return None;
        }
        edits.revision += 1;
        let revision = edits.revision;
        let home = edits.housing.homes.get_mut(&slot).unwrap();
        home.saved = saved;
        home.room = room;
        home.revision = revision;
        edits.housing.pending.remove(&slot);
        Some(Housing::packet(slot, saved))
    }

    pub(super) fn revalidate_housing(&self, edits: &mut WorldEdits, changed: &[([i16; 2], Tile)]) {
        let checked: Vec<_> = edits
            .housing
            .homes
            .iter()
            .filter_map(|(&slot, home)| {
                let bounds = home.room?;
                if !changed.iter().any(|&(point, _)| bounds.contains(point)) {
                    return None;
                }
                let [x, y] = home.saved.position.map(|axis| axis as i16);
                let room = inspect([x, y.saturating_sub(2)], |point| self.tile_at(point, edits));
                Some((slot, room.map(|room| room.bounds)))
            })
            .collect();
        for (slot, bounds) in checked {
            let home = edits.housing.homes.get_mut(&slot).unwrap();
            home.room = bounds;
            if bounds.is_none() {
                home.saved.homeless = true;
                home.revision = edits.revision;
                edits.housing.pending.insert(slot);
            }
        }
    }
}

struct Room {
    bounds: TileBounds,
    home: [i16; 2],
}

fn inspect(start: [i16; 2], mut tile_at: impl FnMut([i16; 2]) -> Option<Tile>) -> Option<Room> {
    const MAX_ROOM: usize = 750;
    let mut bounds = TileBounds::new(start);
    let mut visited = BTreeSet::from([start]);
    let mut queue = VecDeque::from([start]);
    let mut interior = BTreeMap::new();
    let (mut door, mut chair, mut table, mut light) = (false, false, false, false);
    while let Some(point) = queue.pop_front() {
        let tile = tile_at(point)?;
        bounds.include(point);
        let block = tile.block.filter(|_| tile.flags[2] & 4 == 0);
        door |= matches!(block, Some(10 | 11 | 19));
        if is_solid_floor(tile) || matches!(block, Some(10 | 11 | 19)) {
            continue;
        }
        if tile.wall == 0 || crate::players::wall_item(tile.wall).is_none() {
            return None;
        }
        chair |= matches!(block, Some(15 | 79 | 89 | 102));
        table |= matches!(block, Some(14 | 18 | 87 | 88 | 90 | 101));
        light |= matches!(block, Some(4 | 33..=37 | 42 | 49 | 93 | 100 | 149 | 174));
        interior.insert(point, block);
        let [x, y] = point;
        for adjacent in [
            [x.checked_sub(1)?, y],
            [x.checked_add(1)?, y],
            [x, y.checked_sub(1)?],
            [x, y.checked_add(1)?],
        ] {
            if visited.insert(adjacent) {
                if visited.len() > MAX_ROOM {
                    return None;
                }
                queue.push_back(adjacent);
            }
        }
    }
    if visited.len() < 60 || !(door && chair && table && light) {
        return None;
    }
    let center = (i32::from(bounds.start[0]) + i32::from(bounds.end[0]) + 1) / 2;
    let home = interior
        .keys()
        .filter_map(|&[x, y]| {
            let room_to_stand = (0..3).all(|dy| interior.get(&[x, y - dy]) == Some(&None));
            let floor = [x, y + 1];
            (room_to_stand && tile_at(floor).is_some_and(is_solid_floor)).then_some(floor)
        })
        .min_by_key(|&[x, y]| ((i32::from(x) - center).abs(), -y, -x))?;
    Some(Room { bounds, home })
}
