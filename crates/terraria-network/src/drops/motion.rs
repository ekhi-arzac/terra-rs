//! Fixed-step movement for ordinary drops on dry terrain.
use crate::terrain::is_solid_floor;
use terraria_protocol::DroppedItem;
use terraria_world::Tile;

// WorldItem uses a 16-by-16 collision box independent of the item type.
const TILE_SIZE: f32 = 16.;
const ITEM_SIZE: f32 = 16.;
const GRAVITY: f32 = 0.1;
const FALL_LIMIT: f32 = 7.;

type SampleTile<'a> = dyn FnMut([i16; 2]) -> Option<Tile> + 'a;

fn tile_span(start: f32) -> std::ops::RangeInclusive<i16> {
    (start / TILE_SIZE).floor() as i16..=((start + ITEM_SIZE) / TILE_SIZE).ceil() as i16 - 1
}

fn floats(item: i16) -> bool {
    // ItemNoGravity entries in the installed release.
    matches!(item, 520 | 521 | 547..=549 | 575 | 3453..=3459 | 3580 | 3581 | 4143)
}

fn contact(
    position: [f32; 2],
    axis: usize,
    target: f32,
    tile_at: &mut SampleTile<'_>,
) -> Option<f32> {
    let start = position[axis];
    let forward = target > start;
    if target == start {
        return None;
    }
    let (first, last, direction) = if forward {
        (
            ((start + ITEM_SIZE) / TILE_SIZE).ceil() as i16,
            ((target + ITEM_SIZE) / TILE_SIZE).ceil() as i16 - 1,
            1,
        )
    } else {
        (
            (start / TILE_SIZE).floor() as i16 - 1,
            (target / TILE_SIZE).floor() as i16,
            -1,
        )
    };
    for offset in 0..((last - first) * direction + 1) {
        let crossed = first + offset * direction;
        let hit = tile_span(position[1 - axis]).any(|other| {
            let address = if axis == 0 {
                [crossed, other]
            } else {
                [other, crossed]
            };
            tile_at(address).is_some_and(|tile| {
                is_solid_floor(tile) && (tile.block != Some(19) || (axis == 1 && forward))
            })
        });
        if hit {
            return Some(if forward {
                f32::from(crossed) * TILE_SIZE - ITEM_SIZE
            } else {
                f32::from(crossed + 1) * TILE_SIZE
            });
        }
    }
    None
}

fn damp(component: f32) -> f32 {
    let next = component * 0.95;
    if next.abs() < 0.1 { 0. } else { next }
}

pub(super) fn advance(
    item: &mut DroppedItem,
    world_size: [i16; 2],
    tile_at: &mut SampleTile<'_>,
) -> bool {
    let limits = world_size.map(|tiles| f32::from(tiles) * TILE_SIZE - ITEM_SIZE);
    let [x, y] = item.position;
    if !(0.0..=limits[0]).contains(&x)
        || !(0.0..=limits[1]).contains(&y)
        || item.shimmer.is_some_and(|(shimmered, _)| shimmered)
        || tile_span(x).any(|x| {
            tile_span(y).any(|y| tile_at([x, y]).is_some_and(|tile| tile.liquid.is_some()))
        })
    {
        return false;
    }
    let [vx, vy] = item.velocity;
    item.velocity = [
        damp(vx).clamp(-TILE_SIZE, TILE_SIZE),
        if floats(item.item) {
            damp(vy).clamp(-TILE_SIZE, TILE_SIZE)
        } else {
            (vy + GRAVITY).clamp(-TILE_SIZE, FALL_LIMIT)
        },
    ];
    for (axis, limit) in limits.into_iter().enumerate() {
        let desired = item.position[axis] + item.velocity[axis];
        let target = desired.clamp(0., limit);
        let impact = contact(item.position, axis, target, tile_at);
        item.position[axis] = impact.unwrap_or(target);
        if impact.is_some() || desired != target {
            item.velocity[axis] = 0.;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walls_stop_horizontal_motion_and_platforms_stop_only_descending_items() {
        let mut sample = |[x, y]: [i16; 2]| {
            let block = if x == 4 {
                Some(1)
            } else if y == 5 {
                Some(19)
            } else {
                None
            };
            Some(Tile {
                block,
                ..Tile::default()
            })
        };
        let mut item = DroppedItem {
            slot: 0,
            position: [47., 97.],
            velocity: [6., -7.],
            stack: 1,
            prefix: 0,
            ownership: 0,
            item: 3,
            shimmer: None,
            enemy_delay: None,
        };
        advance(&mut item, [100; 2], &mut sample);
        assert_eq!(item.position[0], 48.);
        assert_eq!(item.velocity[0], 0.);
        for _ in 0..200 {
            advance(&mut item, [100; 2], &mut sample);
        }
        assert_eq!(item.position, [48., 64.]);
        assert_eq!(item.velocity, [0.; 2]);
    }
}
