//! Saved town residents as they appear before the first simulation tick.
use std::collections::BTreeMap;
use terraria_protocol::{NpcLife, NpcSync, Packet};
use terraria_world::{Tile, World};

pub(super) struct Resident {
    pub sync: NpcSync,
    pub name: Packet,
    pub home: Packet,
}

impl Resident {
    pub fn load(world: &World) -> Result<Vec<Self>, terraria_world::Error> {
        let assigned = world.assigned_town_rooms()?;
        let mut residents = Vec::new();
        let mut unusable_homes = BTreeMap::new();
        for (index, npc) in world.npcs().iter().enumerate() {
            let Some(town) = &npc.town else { continue };
            // Types verified from a populated town on the 1.4.6.1 server.
            if !matches!(
                npc.kind,
                17..=20 | 22 | 37..=38 | 54 | 107..=108 | 124 | 142 | 160 |
                178 | 207..=209 | 227..=229 | 353 | 369 | 441 | 550 | 588 |
                633 | 637..=638 | 656 | 663
            ) {
                continue;
            }
            let slot = index as i16;
            let sync = NpcSync {
                slot: index as u8,
                generation: 0,
                position: npc.position,
                velocity: [0.; 2],
                target: 255,
                right: false,
                down: true,
                sprite_right: false,
                ai: [None; 4],
                kind: npc.kind as i16,
                scaled_players: None,
                statue: false,
                difficulty: None,
                spawning: false,
                shimmer: false,
                life: NpcLife::Full,
                release_owner: None,
            };
            let name = Packet::NpcName {
                slot,
                name: town.name.clone(),
                variation: town.variation.unwrap_or(0),
            };
            let unusable = if town.homeless || matches!(npc.kind, 37 | 368 | 453) {
                false
            } else if let Some(&unusable) = unusable_homes.get(&town.home) {
                unusable
            } else {
                let unusable = has_no_room_start(world, town.home)?;
                unusable_homes.insert(town.home, unusable);
                unusable
            };
            let state = if town.homeless || unusable {
                1
            } else if assigned.contains(&npc.kind) {
                2
            } else {
                0
            };
            let home = Packet::NpcHome {
                slot,
                position: town.home.map(|c| c as i16),
                state,
            };
            residents.push(Self { sync, name, home });
        }
        Ok(residents)
    }
}

fn has_no_room_start(world: &World, [x, y]: [i32; 2]) -> Result<bool, terraria_world::Error> {
    let width = world.metadata().width as i32;
    let height = world.metadata().height as i32;
    // The fallback starts are within ten cells, and each checks two more on both axes.
    const RADIUS: usize = 12;
    const SIDE: usize = 2 * RADIUS + 1;
    if !(RADIUS as i32..width - RADIUS as i32).contains(&x)
        || !(RADIUS as i32..height - RADIUS as i32).contains(&y)
    {
        return Ok(false);
    }
    let mut area = [[Tile::default(); SIDE]; SIDE];
    for (dy, row) in area.iter_mut().enumerate() {
        for (dx, tile) in row.iter_mut().enumerate() {
            *tile = world.tile(
                (x - RADIUS as i32) as u32 + dx as u32,
                (y - RADIUS as i32) as u32 + dy as u32,
            )?;
        }
    }

    // An enclosed room must start outside solid blocks and have foreground or background
    // shelter along both axes. Count unfamiliar blocks and walls as possible shelter.
    let could_start_room = |x: usize, y: usize| {
        let active = |tile: Tile| tile.flags[2] & 4 == 0;
        let start = area[y][x];
        let known_solid = active(start) && matches!(start.block, Some(0..=2 | 30));
        // Ordinary chests are furniture and do not count as room boundaries.
        let shelter = |tile: Tile| {
            tile.wall != 0 || (active(tile) && tile.block.is_some_and(|block| block != 21))
        };
        !known_solid
            && area[y][x - 2..=x + 2].iter().copied().any(shelter)
            && area[y - 2..=y + 2].iter().any(|row| shelter(row[x]))
    };
    let center = RADIUS - 1..=RADIUS + 1;
    let nearby = center
        .clone()
        .any(|x| center.clone().any(|y| could_start_room(x, y)));
    if nearby {
        return Ok(false);
    }
    let fallback = (2..SIDE - 2)
        .step_by(2)
        .any(|x| (2..SIDE - 2).step_by(2).any(|y| could_start_room(x, y)));
    Ok(!fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_air_with_a_chest_cannot_support_a_saved_home() -> Result<(), terraria_world::Error> {
        let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
        assert_eq!(world.tile(2095, 232)?.block, Some(21));
        assert!(has_no_room_start(&world, [2095, 232])?);

        // A candidate at the edge of the fallback search keeps the saved assignment.
        let possible_room = world.with_edits(
            &BTreeMap::from([(
                [2105, 242],
                Tile {
                    wall: 4,
                    ..Tile::default()
                },
            )]),
            &BTreeMap::new(),
        )?;
        assert!(!has_no_room_start(&possible_room, [2095, 232])?);
        Ok(())
    }
}
