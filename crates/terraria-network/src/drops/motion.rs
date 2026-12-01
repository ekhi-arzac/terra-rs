//! Fixed-step movement for ordinary drops on terrain and in supported liquids.
use super::shimmer;
use crate::collision::{SampleTile, TILE_SIZE, contact, tile_span};
use terraria_protocol::DroppedItem;
use terraria_world::Liquid;

// WorldItem uses a 16-by-16 collision box independent of the item type.
const ITEM_SIZE: f32 = 16.;
const GRAVITY: f32 = 0.1;
const FALL_LIMIT: f32 = 7.;

fn immersion([x, y]: [f32; 2], tile_at: &mut SampleTile<'_>) -> Option<Liquid> {
    // Liquid contact uses the central 10-by-8 region of the item box.
    let left = x + 3.;
    let top = y + 4.;
    for column in tile_span(left, 10.) {
        for row in tile_span(top, 8.) {
            if let Some((kind, amount)) = tile_at([column, row]).and_then(|tile| tile.liquid)
                && amount > 0
            {
                let air_height = (256. - f32::from(amount)) / TILE_SIZE;
                let surface = f32::from(row) * TILE_SIZE + air_height;
                let depth = TILE_SIZE - air_height.floor();
                if top + 8. > surface && top < surface + depth {
                    return Some(kind);
                }
            }
        }
    }
    None
}

fn floats(item: i16) -> bool {
    // ItemNoGravity entries in the installed release.
    matches!(item, 520 | 521 | 547..=549 | 575 | 3453..=3459 | 3580 | 3581 | 4143)
}

fn damp(component: f32) -> f32 {
    let next = component * 0.95;
    if next.abs() < 0.1 { 0. } else { next }
}

fn belt_speed([x, y]: [f32; 2], tile_at: &mut SampleTile<'_>) -> f32 {
    // The contact pass uses integer item coordinates and weights each belt by
    // the width of its contact with the bottom edge.
    let left = x.trunc();
    let bottom = y.trunc() + ITEM_SIZE;
    let row = (bottom / TILE_SIZE).floor() as i16;
    let offset = bottom - f32::from(row) * TILE_SIZE;
    let shape = match offset {
        0. => 0,
        8. => 0x10,
        _ => return 0.,
    };
    let mut support = 0.;
    for column in tile_span(left, ITEM_SIZE) {
        let Some(tile) = tile_at([column, row]) else {
            continue;
        };
        if tile.flags[1] & 0x70 != shape || tile.flags[2] & 4 != 0 {
            continue;
        }
        let direction = match tile.block {
            Some(421) => 1.,
            Some(422) => -1.,
            _ => continue,
        };
        let edge = f32::from(column) * TILE_SIZE;
        let overlap = (left + ITEM_SIZE).min(edge + TILE_SIZE) - left.max(edge);
        support += direction * overlap;
    }
    let speed: f32 = match support.abs() {
        n if n > 8. => 2.5,
        n if n > 4. => 1.25,
        n if n > 0. => 0.75,
        _ => return 0.,
    };
    speed.copysign(support)
}

pub(super) fn advance(
    item: &mut DroppedItem,
    previous_liquid: &mut Option<Liquid>,
    world_size: [i16; 2],
    tile_at: &mut SampleTile<'_>,
) -> bool {
    let limits = world_size.map(|tiles| f32::from(tiles) * TILE_SIZE - ITEM_SIZE);
    let [x, y] = item.position;
    if !(0.0..=limits[0]).contains(&x) || !(0.0..=limits[1]).contains(&y) {
        *previous_liquid = None;
        return false;
    }
    let (gravity, fall_limit, drag) = match *previous_liquid {
        Some(Liquid::Water | Liquid::Lava) => (0.08, 5., 0.5),
        Some(Liquid::Honey) => (0.05, 3., 0.25),
        Some(Liquid::Shimmer) => (0.065, 4., 0.375),
        _ => (GRAVITY, FALL_LIMIT, 0.5),
    };
    let liquid = immersion(item.position, tile_at);
    *previous_liquid = liquid;
    let [vx, vy] = item.velocity;
    // Drag scales the displacement from the previous velocity. Solid contacts
    // still use the full newly accelerated velocity to find the support face.
    let wet_step = [vx, vy].map(|speed| speed.clamp(-TILE_SIZE, TILE_SIZE) * drag);
    item.velocity = [
        damp(vx).clamp(-TILE_SIZE, TILE_SIZE),
        if item.shimmer.is_some_and(|(converted, _)| converted) {
            shimmer::rise_velocity(*item, liquid, tile_at).clamp(-TILE_SIZE, TILE_SIZE)
        } else if floats(item.item) {
            damp(vy).clamp(-TILE_SIZE, TILE_SIZE)
        } else {
            (vy + gravity).clamp(-TILE_SIZE, fall_limit)
        },
    ];
    let belt = belt_speed(item.position, tile_at);
    if belt > 0. && item.velocity[0] < belt {
        item.velocity[0] = (item.velocity[0] + belt * 0.1).min(belt);
    } else if belt < 0. && item.velocity[0] > belt {
        item.velocity[0] = (item.velocity[0] + belt * 0.1).max(belt);
    }
    for (axis, limit) in limits.into_iter().enumerate() {
        let desired = item.position[axis] + item.velocity[axis];
        let target = desired.clamp(0., limit);
        let impact = contact(item.position, [ITEM_SIZE; 2], axis, target, tile_at);
        if impact.is_some() || desired != target {
            item.position[axis] = impact.unwrap_or(target);
            item.velocity[axis] = 0.;
        } else if liquid.is_some() {
            let step = (item.position[axis] + wet_step[axis]).clamp(0., limit);
            item.position[axis] = step;
        } else {
            item.position[axis] = target;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use terraria_world::Tile;

    #[test]
    fn flat_conveyor_contacts_weigh_opposing_belts_and_skip_inactive_cells() {
        let mut sample = |[x, y]: [i16; 2]| {
            (y == 5).then_some(Tile {
                block: Some(if x == 4 { 421 } else { 422 }),
                flags: [0, 0, if x == 6 { 4 } else { 0 }, 0],
                ..Tile::default()
            })
        };
        assert_eq!(belt_speed([64., 64.], &mut sample), 2.5);
        assert_eq!(belt_speed([67.9, 64.], &mut sample), 2.5);
        assert_eq!(belt_speed([68., 64.], &mut sample), 1.25);
        assert_eq!(belt_speed([70., 64.], &mut sample), 0.75);
        assert_eq!(belt_speed([72., 64.], &mut sample), 0.);
        assert_eq!(belt_speed([74., 64.], &mut sample), -0.75);
        assert_eq!(belt_speed([80., 63.], &mut sample), 0.);
        assert_eq!(belt_speed([96., 64.], &mut sample), 0.);
    }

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
        let mut liquid = None;
        advance(&mut item, &mut liquid, [100; 2], &mut sample);
        assert_eq!(item.position[0], 48.);
        assert_eq!(item.velocity[0], 0.);
        for _ in 0..200 {
            advance(&mut item, &mut liquid, [100; 2], &mut sample);
        }
        assert_eq!(item.position, [48., 64.]);
        assert_eq!(item.velocity, [0.; 2]);
    }

    #[test]
    fn half_block_sides_and_mirrored_ceiling_slopes_use_the_swept_box() {
        let at = |shape: u8| {
            move |address| {
                (address == [4, 5]).then_some(Tile {
                    block: Some(1),
                    flags: [0, shape << 4, 0, 0],
                    ..Tile::default()
                })
            }
        };
        assert_eq!(
            contact([47., 71.], [ITEM_SIZE; 2], 0, 50., &mut at(1)),
            None
        );
        assert_eq!(
            contact([47., 73.], [ITEM_SIZE; 2], 0, 50., &mut at(1)),
            Some(48.)
        );
        assert_eq!(
            contact([70., 93.], [ITEM_SIZE; 2], 1, 88., &mut at(4)),
            Some(90.)
        );
        assert_eq!(
            contact([58., 93.], [ITEM_SIZE; 2], 1, 88., &mut at(5)),
            Some(90.)
        );
    }

    #[test]
    fn the_liquid_surface_must_intersect_the_inner_box() {
        let mut sample = |cell| {
            (cell == [4, 5]).then_some(Tile {
                liquid: Some((Liquid::Water, 64)),
                ..Tile::default()
            })
        };
        assert_eq!(immersion([64., 80.], &mut sample), None);
        assert_eq!(immersion([64., 81.], &mut sample), Some(Liquid::Water));
        assert_eq!(immersion([76., 81.], &mut sample), Some(Liquid::Water));
        assert_eq!(immersion([77., 81.], &mut sample), None);
    }
}
