//! Advance the wire-visible state of immersed ore and its converted stack.
use crate::collision::{SampleTile, TILE_SIZE};
use crate::item_rules::shimmer_ore;
use terraria_protocol::DroppedItem;
use terraria_world::Liquid;

const TIME_STEP: f32 = 0.01;

pub(super) fn needs_tick(item: DroppedItem, immersion: Option<Liquid>) -> bool {
    let (converted, time) = item.shimmer.unwrap_or_default();
    time > 0.
        || (!converted && immersion == Some(Liquid::Shimmer) && shimmer_ore(item.item).is_some())
}

fn shimmer_in(cell: [i16; 2], tiles: &mut SampleTile<'_>) -> bool {
    matches!(
        tiles(cell).and_then(|tile| tile.liquid),
        Some((Liquid::Shimmer, 1..))
    )
}

pub(super) fn update(
    item: &mut DroppedItem,
    immersion: Option<Liquid>,
    unreserved: bool,
    tiles: &mut SampleTile<'_>,
) -> bool {
    let (converted, time) = item.shimmer.unwrap_or_default();
    let time = time.clamp(0., 1.);
    if !converted
        && immersion == Some(Liquid::Shimmer)
        && let Some(output) = shimmer_ore(item.item)
        && shimmer_in(
            [
                ((item.position[0] + TILE_SIZE / 2.) / TILE_SIZE) as i16,
                (item.position[1] / TILE_SIZE - 1.) as i16,
            ],
            tiles,
        )
    {
        let time = (time + TIME_STEP).min(1.);
        if time > 0.9 && unreserved {
            item.item = output;
            item.prefix = 0;
            item.velocity = item.velocity.map(|speed| speed * 0.1);
            item.shimmer = Some((true, 1.));
            return true;
        }
        item.shimmer = Some((false, time));
    } else {
        let time = (time - TIME_STEP).max(0.);
        item.shimmer = (converted || time > 0.).then_some((converted, time));
    }
    false
}

pub(super) fn rise_velocity(
    item: DroppedItem,
    immersion: Option<Liquid>,
    tiles: &mut SampleTile<'_>,
) -> f32 {
    let [x, y] = item
        .position
        .map(|p| ((p + TILE_SIZE / 2.) / TILE_SIZE) as i16);
    let speed = item.velocity[1];
    if immersion == Some(Liquid::Shimmer)
        || shimmer_in([x, y], tiles)
        || shimmer_in([x, y.saturating_add(1)], tiles)
    {
        if speed > -4. { speed - 0.05 } else { speed }
    } else if speed.abs() < 0.01 {
        0.
    } else {
        speed * 0.9
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use terraria_world::Tile;

    #[test]
    fn a_reserved_ore_can_charge_and_converts_once_when_released() {
        let mut item = DroppedItem {
            slot: 1,
            item: 12,
            stack: 7,
            prefix: 0,
            position: [80., 80.],
            velocity: [0.; 2],
            ownership: 0,
            shimmer: None,
            enemy_delay: None,
        };
        let liquid = Some(Liquid::Shimmer);
        let mut tile = |_| {
            Some(Tile {
                liquid: Some((Liquid::Shimmer, 255)),
                ..Tile::default()
            })
        };
        for _ in 0..110 {
            assert!(!update(&mut item, liquid, false, &mut tile));
        }
        assert_eq!((item.item, item.shimmer), (12, Some((false, 1.))));
        assert!(update(&mut item, liquid, true, &mut tile));
        assert_eq!(
            (item.item, item.stack, item.shimmer),
            (133, 7, Some((true, 1.)))
        );
        for _ in 0..110 {
            assert!(!update(&mut item, liquid, true, &mut tile));
        }
        assert_eq!(item.shimmer, Some((true, 0.)));
    }
}
