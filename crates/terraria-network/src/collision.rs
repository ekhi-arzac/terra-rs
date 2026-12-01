//! Swept bounding boxes against the loaded solid tiles.
use crate::terrain::is_solid_floor;
use terraria_world::Tile;

pub(super) const TILE_SIZE: f32 = 16.;

pub(super) type SampleTile<'a> = dyn FnMut([i16; 2]) -> Option<Tile> + 'a;

pub(super) fn tile_span(start: f32, extent: f32) -> std::ops::RangeInclusive<i16> {
    (start / TILE_SIZE).floor() as i16..=((start + extent) / TILE_SIZE).ceil() as i16 - 1
}

// Return the first face of the solid shape along the sweep axis. The other axis
// supplies the overlap within this tile, so a diagonal can use either box corner.
fn surface(mut tile: Tile, axis: usize, forward: bool, [low, high]: [f32; 2]) -> Option<f32> {
    let shape = (tile.flags[1] & 0x70) >> 4;
    tile.flags[1] &= !0x70;
    if shape > 5 || !is_solid_floor(tile) || (tile.block == Some(19) && (axis == 0 || !forward)) {
        return None;
    }
    Some(match (axis, forward, shape) {
        (1, true, 1) => 8.,
        (1, true, 2) => low,
        (1, true, 3) => TILE_SIZE - high,
        (1, false, 4) => TILE_SIZE - low,
        (1, false, 5) => high,
        (0, _, 1) if high <= 8. => return None,
        (0, false, 2) => high,
        (0, true, 3) => TILE_SIZE - high,
        (0, false, 4) => TILE_SIZE - low,
        (0, true, 5) => low,
        (_, true, _) => 0.,
        (_, false, _) => TILE_SIZE,
    })
}

pub(super) fn contact(
    position: [f32; 2],
    size: [f32; 2],
    axis: usize,
    target: f32,
    tile_at: &mut SampleTile<'_>,
) -> Option<f32> {
    let start = position[axis];
    let forward = target > start;
    if target == start {
        return None;
    }
    let leading = if forward { size[axis] } else { 0. };
    let span = start.min(target)..=start.max(target);
    let first = ((*span.start() + leading) / TILE_SIZE).floor() as i16 - i16::from(!forward);
    let last = ((*span.end() + leading) / TILE_SIZE).floor() as i16;
    let other_start = position[1 - axis];
    let other_size = size[1 - axis];
    let mut nearest = None;
    for crossed in first..=last {
        for other in tile_span(other_start, other_size) {
            let address = if axis == 0 {
                [crossed, other]
            } else {
                [other, crossed]
            };
            let tile_start = f32::from(other) * TILE_SIZE;
            let overlap = [
                (other_start - tile_start).max(0.),
                (other_start + other_size - tile_start).min(TILE_SIZE),
            ];
            let Some(face) =
                tile_at(address).and_then(|tile| surface(tile, axis, forward, overlap))
            else {
                continue;
            };
            let impact = f32::from(crossed) * TILE_SIZE + face - leading;
            if span.contains(&impact)
                && nearest.is_none_or(|hit| if forward { impact < hit } else { impact > hit })
            {
                nearest = Some(impact);
            }
        }
    }
    nearest
}
