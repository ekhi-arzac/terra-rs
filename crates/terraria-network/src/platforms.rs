//! Frame and item identifiers for platform terrain exchanged with 1.4.6 clients.
use crate::terrain::{LoadedWorld, is_solid_floor};
use terraria_world::Tile;

pub(super) const BLOCK: u16 = 19;
const ITEMS: [i16; 70] = [
    94, 631, 632, 633, 634, 913, 1384, 1385, 1386, 1387, 1388, 1389, 1418, 1457, 1702, 1796, 1818,
    2518, 2549, 2566, 2581, 2627, 2628, 2629, 2630, 2744, 2822, 3144, 3146, 3145, 3903, 3904, 3905,
    3906, 3907, 3908, 3945, 3957, 4159, 4180, 4201, 4222, 4311, 4416, 4580, 5162, 5183, 5204, 5292,
    5544, 5562, 5615, 5703, 5726, 5751, 5770, 5791, 5812, 5833, 5852, 5872, 5912, 5946, 5989, 6012,
    6035, 6058, 6081, 6103, 6125,
];

pub(super) fn placed(tile: Tile, style: u8) -> Option<Tile> {
    ITEMS.get(usize::from(style))?;
    let mut tile = LoadedWorld::with_block(tile, Some(BLOCK));
    tile.frame = Some((90, i16::from(style) * 18));
    Some(tile)
}

pub(super) fn dropped(tile: Tile) -> Option<i16> {
    if tile.block != Some(BLOCK) {
        return None;
    }
    let (_, row) = tile.frame?;
    if row < 0 || row % 18 != 0 {
        return None;
    }
    ITEMS.get((row / 18) as usize).copied()
}

fn shape(tile: Tile) -> u8 {
    (tile.flags[1] & 0x70) >> 4
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Neighbor {
    Gap,
    Platform(u8),
    Solid,
}

fn frame(tile: Tile, surrounding: impl Fn(i16, i16) -> Tile) -> Option<i16> {
    use Neighbor::*;
    let current = shape(tile);
    let horizontal = |dx| {
        let other = surrounding(dx, 0);
        if other.block == Some(BLOCK) && (shape(other) == 1) == (current == 1) {
            Platform(shape(other))
        } else if other.block != Some(BLOCK) && current != 1 && is_solid_floor(other) {
            Solid
        } else {
            Gap
        }
    };
    let left = horizontal(-1);
    let right = horizontal(1);
    let above_left = surrounding(-1, -1);
    let above_right = surrounding(1, -1);
    let connected_down = |dx, opposite| {
        let next = surrounding(dx, 1);
        if next.block == Some(BLOCK) {
            shape(next) != opposite
        } else {
            is_solid_floor(next)
        }
    };
    let is_diagonal =
        |other: Tile, direction| other.block == Some(BLOCK) && shape(other) == direction;
    match current {
        // Stairs in each direction have separate frames for ends, landings and connected runs.
        2 => Some(if right == Platform(0) {
            468
        } else {
            let upstream = left != Gap || is_diagonal(above_left, 2);
            match (upstream, connected_down(1, 3)) {
                (true, true) => 180,
                (true, false) => 360,
                (false, true) => 396,
                (false, false) => 432,
            }
        }),
        3 => Some(if left == Platform(0) {
            450
        } else {
            let upstream = right != Gap || is_diagonal(above_right, 3);
            match (upstream, connected_down(-1, 2)) {
                (true, true) => 144,
                (true, false) => 342,
                (false, true) => 378,
                (false, false) => 414,
            }
        }),
        0 | 1 => {
            let left_link = left != Gap || current == 0 && is_diagonal(above_left, 2);
            let right_link = right != Gap || current == 0 && is_diagonal(above_right, 3);
            match (left, right, left_link, right_link) {
                (Solid, Solid, _, _) => Some(90),
                (Solid, _, _, true) => Some(54),
                (_, Solid, true, _) => Some(72),
                (Solid, _, _, false) => Some(108),
                (_, Solid, false, _) => Some(126),
                (Platform(3), Platform(2), _, _) => Some(252),
                (Platform(3), _, true, true) => Some(216),
                (_, Platform(2), true, true) => Some(234),
                (Platform(3), _, true, false) => Some(270),
                (_, Platform(2), false, true) => Some(288),
                (_, _, true, true) => Some(0),
                (_, _, true, false) => Some(18),
                (_, _, false, true) => Some(36),
                _ => Some(90),
            }
        }
        _ => None,
    }
}

/// Apply neighboring frame changes to the same atomic terrain batch.
pub(super) fn reframe(world: &LoadedWorld, edits: &mut Vec<([i16; 2], Tile)>, [x, y]: [i16; 2]) {
    let mut additional = Vec::new();
    for column in i32::from(x) - 1..=i32::from(x) + 1 {
        for row in i32::from(y) - 1..=i32::from(y) + 1 {
            let at = [column as i16, row as i16];
            let view = |dx: i16, dy: i16| {
                let Some(x) = at[0].checked_add(dx) else {
                    return Tile::default();
                };
                let Some(y) = at[1].checked_add(dy) else {
                    return Tile::default();
                };
                let pos = [x, y];
                edits
                    .iter()
                    .find(|(p, _)| *p == pos)
                    .map(|(_, t)| *t)
                    .or_else(|| world.tile(pos))
                    .unwrap_or_default()
            };
            let mut tile = view(0, 0);
            if tile.block == Some(BLOCK)
                && let Some((old, style)) = tile.frame
                && let Some(new) = frame(tile, view)
                && new != old
            {
                tile.frame = Some((new, style));
                additional.push((at, tile));
            }
        }
    }

    for (at, tile) in additional {
        if let Some((_, existing)) = edits.iter_mut().find(|(pos, _)| *pos == at) {
            *existing = tile;
        } else {
            edits.push((at, tile));
        }
    }
}
