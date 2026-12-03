//! Select dry, open surface spawn sites for the ordinary daytime slimes.
use crate::{
    collision::{SampleTile, TILE_SIZE},
    terrain::{LoadedWorld, is_ground_cover, is_solid_floor},
};
use terraria_world::{Tile, WorldRandom};

const SEARCH_RADIUS: [i16; 2] = [84, 52];
const VIEW_HALF_SIZE: [f32; 2] = [1022., 639.];
pub(super) const ACTIVE_RANGE: [f32; 2] = [4032., 2520.];
pub(super) const DESPAWN_TICKS: u16 = 750;
pub(super) const NEARBY_LIMIT: usize = 5;

pub(super) fn nearby(center: [f32; 2], position: [f32; 2]) -> bool {
    (0..2).all(|axis| (center[axis] - position[axis]).abs() < ACTIVE_RANGE[axis])
}

fn visible(center: [f32; 2], cell: [i16; 2]) -> bool {
    (0..2).all(|axis| {
        let edge = f32::from(cell[axis]) * TILE_SIZE;
        edge < center[axis] + VIEW_HALF_SIZE[axis]
            && edge + TILE_SIZE > center[axis] - VIEW_HALF_SIZE[axis]
    })
}

fn clear(tile: Tile) -> bool {
    tile.flags[2] & 4 != 0
        || tile
            .block
            .is_none_or(|block| is_ground_cover(block) || block == 5)
}

pub(super) fn pick_ground(
    world: &LoadedWorld,
    player: [f32; 2],
    viewers: &[[f32; 2]],
    random: &mut WorldRandom,
) -> Option<[i16; 2]> {
    let columns = player.map(|p| (p / TILE_SIZE) as i32);
    let low: [_; 2] =
        std::array::from_fn(|axis| (columns[axis] - i32::from(SEARCH_RADIUS[axis])).max(3));
    let high: [_; 2] = std::array::from_fn(|axis| {
        (columns[axis] + i32::from(SEARCH_RADIUS[axis])).min(i32::from(world.data.size[axis]) - 1)
    });
    if (0..2).any(|axis| low[axis] >= high[axis]) {
        return None;
    }
    let ceiling = low[1].max((world.surface() * 0.35) as i32) as i16;
    let bottom = high[1].min((world.surface() as i32).saturating_add(1)) as i16;
    if ceiling >= bottom {
        return None;
    }
    world.with_tile_cache(|_, tile_at| {
        (0..50).find_map(|_| {
            let x = low[0] as i16 + random.next_below((high[0] - low[0]) as u16) as i16;
            let start = ceiling + random.next_below((bottom - ceiling) as u16) as i16;
            let ground = open_grass(x, start, bottom, tile_at)?;
            (!viewers
                .iter()
                .copied()
                .any(|center| visible(center, ground)))
            .then_some(ground)
        })
    })
}

fn open_grass(x: i16, start: i16, bottom: i16, tile_at: &mut SampleTile<'_>) -> Option<[i16; 2]> {
    let start_tile = tile_at([x, start])?;
    if !clear(start_tile) || start_tile.wall != 0 || start_tile.liquid.is_some() {
        return None;
    }
    let ground = (start + 1..bottom).find(|&y| tile_at([x, y]).is_none_or(|tile| !clear(tile)))?;
    let floor = tile_at([x, ground])?;
    if floor.block != Some(2) || !is_solid_floor(floor) || floor.liquid.is_some() {
        return None;
    }
    let suitable = (x - 1..=x + 1).all(|column| {
        (ground - 3..ground).all(|row| {
            tile_at([column, row])
                .is_some_and(|tile| clear(tile) && tile.wall == 0 && tile.liquid.is_none())
        })
    });
    suitable.then_some([x, ground])
}
