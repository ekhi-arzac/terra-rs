//! The two NPC lists and shimmer flags written by release 326.
use crate::Error;
use terraria_binary::Reader;

#[derive(Clone, Debug)]
pub struct Npc {
    pub kind: i32,
    pub position: [f32; 2],
    pub town: Option<TownNpc>,
}

#[derive(Clone, Debug)]
pub struct TownNpc {
    pub name: String,
    pub homeless: bool,
    pub home: [i32; 2],
    pub variation: Option<i32>,
    pub homeless_despawn: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedTownHome {
    pub position: [i32; 2],
    pub homeless: bool,
    pub assignment: Option<[i32; 2]>,
}

pub(crate) struct TownHomeOffsets {
    pub home: usize,
    pub despawn: usize,
}

pub(crate) struct NpcSection {
    pub shimmered: Vec<i32>,
    pub npcs: Vec<Npc>,
    pub non_town_start: usize,
    pub town_home_offsets: Vec<TownHomeOffsets>,
}

pub(crate) fn read(bytes: &[u8]) -> Result<NpcSection, Error> {
    let mut r = Reader(bytes);
    let count = usize::try_from(r.i32()?).map_err(|_| Error::Invalid("negative shimmer count"))?;
    if count > r.0.len() / 4 {
        return Err(Error::Invalid("shimmer count exceeds NPC section"));
    }
    let shimmered = (0..count).map(|_| r.i32()).collect::<Result<_, _>>()?;
    let mut npcs = Vec::new();
    let mut non_town_start = 0;
    let mut town_home_offsets = Vec::new();
    for is_town in [true, false] {
        if !is_town {
            non_town_start = bytes.len() - r.0.len();
        }
        while r.byte()? != 0 {
            if npcs.len() >= usize::from(terraria_protocol::MAX_NPCS) {
                return Err(Error::Invalid("saved NPC slot limit"));
            }
            let kind = r.i32()?;
            let name = if is_town {
                Some(r.string()?.to_owned())
            } else {
                None
            };
            let position = [r.f32()?, r.f32()?];
            if !position.iter().all(|n| n.is_finite()) {
                return Err(Error::Invalid("saved NPC position"));
            }
            let town = if let Some(name) = name {
                let home_offset = bytes.len() - r.0.len();
                let homeless = r.byte()? != 0;
                let home = r.i32s()?;
                let variation = if r.byte()? & 1 != 0 {
                    Some(r.i32()?)
                } else {
                    None
                };
                let despawn = bytes.len() - r.0.len();
                let homeless_despawn = r.byte()? != 0;
                town_home_offsets.push(TownHomeOffsets {
                    home: home_offset,
                    despawn,
                });
                Some(TownNpc {
                    name,
                    homeless,
                    home,
                    variation,
                    homeless_despawn,
                })
            } else {
                None
            };
            npcs.push(Npc {
                kind,
                position,
                town,
            });
        }
    }
    if !r.0.is_empty() {
        return Err(Error::Invalid("NPC section length"));
    }
    Ok(NpcSection {
        shimmered,
        npcs,
        non_town_start,
        town_home_offsets,
    })
}

impl crate::World {
    /// TownRoomManager keeps one type flag for every serialized (type, x, y) record.
    pub fn assigned_town_rooms(&self) -> Result<std::collections::BTreeSet<i32>, Error> {
        Ok(self
            .town_room_assignments()?
            .into_iter()
            .map(|(kind, _)| kind)
            .collect())
    }

    pub fn town_room_assignments(&self) -> Result<Vec<(i32, [i32; 2])>, Error> {
        let mut r = Reader(&self.data[self.offsets[7]..self.offsets[8]]);
        let count = usize::try_from(r.i32()?).map_err(|_| Error::Invalid("town room count"))?;
        if !r.0.len().is_multiple_of(12) || count != r.0.len() / 12 {
            return Err(Error::Invalid("town room records"));
        }
        (0..count)
            .map(|_| {
                let [kind, x, y] = r.i32s()?;
                Ok((kind, [x, y]))
            })
            .collect()
    }
}
