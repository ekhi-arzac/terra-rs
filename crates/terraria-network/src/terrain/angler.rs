use terraria_protocol::WorldData;
use terraria_world::WorldRandom;

const QUEST_COUNT: u8 = 41;

pub(super) fn pick_quest(world: &WorldData, has_surface: bool, random: &mut WorldRandom) -> u8 {
    let eligible: Vec<_> = (0..QUEST_COUNT)
        .filter(|&quest| eligible(world, has_surface, quest))
        .collect();
    eligible[usize::from(random.next_below(eligible.len() as u16))]
}

fn eligible(world: &WorldData, has_surface: bool, quest: u8) -> bool {
    // The ordered quest table maps indices 0 through 38 to item IDs 2450 through 2488.
    // The last two entries are 4393 and 4394.
    let hardmode = world.progression[0] & 16 != 0;
    let crimson = world.progression[1] & 32 != 0;
    let defeated_boss_or_hardmode =
        world.progression[0] & 0x1e != 0 || world.progression[2] & 0x18 != 0;

    (hardmode || !matches!(quest, 4 | 12 | 13 | 15 | 18 | 21 | 23 | 30 | 33 | 34))
        && (!crimson || !matches!(quest, 4 | 7 | 35))
        && (crimson || !matches!(quest, 13 | 27))
        && (defeated_boss_or_hardmode || !matches!(quest, 3 | 23 | 26))
        && (has_surface
            || !matches!(
                quest,
                2 | 3 | 6 | 8 | 9 | 11 | 17 | 18 | 20 | 23 | 24 | 26 | 29 | 30 | 31 | 33 | 37 | 38
            ))
}
