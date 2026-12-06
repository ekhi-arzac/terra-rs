//! Resolve a cut from the saved trunk and branch frames, then determine its wood drop.
use crate::terrain::{LoadedWorld, is_solid_floor};
use terraria_world::{Tile, WorldRandom};

pub(super) const SAPLING: u16 = 20;
pub(super) const FERTILIZER: i16 = 1019;

fn forest_soil(tile: Tile) -> bool {
    tile.block == Some(2) && is_solid_floor(tile)
}

fn forest_variant(tile: Tile) -> Option<i16> {
    let (frame, row) = tile.frame?;
    (tile.block == Some(SAPLING)
        && matches!(frame, 0 | 18 | 36)
        && matches!(row, 0 | 18)
        && tile.flags[2] & 4 == 0)
        .then_some(frame)
}

pub(super) fn sapling_base(pos: [i16; 2], tile: Tile) -> Option<[i16; 2]> {
    forest_variant(tile)?;
    let [x, y] = pos;
    Some([x, y.checked_add(i16::from(tile.frame?.1 == 0))?])
}

pub(super) fn planting(
    world: &LoadedWorld,
    [x, y]: [i16; 2],
    variant: i16,
) -> Option<[([i16; 2], Tile); 2]> {
    let top = [x, y.checked_sub(1)?];
    let base = [x, y];
    if !forest_soil(world.tile([x, y.checked_add(1)?])?) {
        return None;
    }
    let (up, down) = (world.tile(top)?, world.tile(base)?);
    if [up, down]
        .iter()
        .any(|tile| tile.block.is_some() || tile.liquid.is_some())
    {
        return None;
    }
    Some([
        (
            top,
            Tile {
                frame: Some((variant, 0)),
                ..LoadedWorld::with_block(up, Some(SAPLING))
            },
        ),
        (
            base,
            Tile {
                frame: Some((variant, 18)),
                ..LoadedWorld::with_block(down, Some(SAPLING))
            },
        ),
    ])
}

fn forest_sapling(world: &LoadedWorld, [x, y]: [i16; 2]) -> Option<[([i16; 2], Tile); 2]> {
    let above = [x, y.checked_sub(1)?];
    let (up, down) = (world.tile(above)?, world.tile([x, y])?);
    let frame = forest_variant(down)?;
    if down.frame != Some((frame, 18))
        || up.frame != Some((frame, 0))
        || forest_variant(up).is_none()
    {
        return None;
    }
    Some([(above, up), ([x, y], down)])
}

pub(super) fn sapling_removal(
    world: &LoadedWorld,
    pos: [i16; 2],
    tile: Tile,
) -> Option<[([i16; 2], Tile); 2]> {
    let base = sapling_base(pos, tile)?;
    Some(forest_sapling(world, base)?.map(|(pos, tile)| (pos, LoadedWorld::with_block(tile, None))))
}

pub(super) fn mature(
    world: &LoadedWorld,
    base @ [x, y]: [i16; 2],
    random: &mut WorldRandom,
) -> Option<Vec<([i16; 2], Tile)>> {
    forest_sapling(world, base)?;
    let floor = y.checked_add(1)?;
    if f64::from(y) > world.surface() - 1. {
        return None;
    }
    let support = world.tile([x, floor])?;
    if !forest_soil(support) || support.liquid.is_some() {
        return None;
    }
    let height = 5 + random.next_below(12) as i16;
    let mut trunk = Vec::with_capacity(height as usize);
    for row in (y.checked_sub(height + 3)?..=y).rev() {
        for column in x.checked_sub(2)?..=x.checked_add(2)? {
            let point = [column, row];
            let tile = world.tile(point)?;
            let old_sapling = column == x && y - row <= 1;
            if tile.liquid.is_some() || tile.wall != 0 || (tile.block.is_some() && !old_sapling) {
                return None;
            }
            if column != x || y - row >= height {
                continue;
            }
            let frame = if row == y - height + 1 {
                (22, 198)
            } else {
                (0, (random.next_below(3) * 22) as i16)
            };
            let mut grown = LoadedWorld::with_block(tile, Some(5));
            grown.block_paint = support.block_paint;
            grown.flags[3] |= support.flags[3] & 0x0a;
            grown.frame = Some(frame);
            trunk.push((point, grown));
        }
    }
    Some(trunk)
}

pub(super) struct Harvest {
    pub tiles: Vec<([i16; 2], Tile)>,
    pub wood: i16,
    pub forest_crown: Option<[i16; 2]>,
}

fn side_attachment(tile: Tile) -> i16 {
    if tile.block == Some(323) {
        return 0; // Palm trunks occupy one column.
    }
    match tile.frame {
        Some((44, 132 | 154 | 176 | 198 | 220 | 242) | (66, 0 | 22 | 44)) => 1,
        Some((22, 132 | 154 | 176) | (66, 198 | 220 | 242) | (88, 66 | 88 | 110)) => -1,
        _ => 0,
    }
}

pub(super) fn is_tree(tile: Tile) -> bool {
    matches!(tile.block, Some(5 | 323 | 596 | 616 | 634))
}

pub(super) fn harvest(world: &LoadedWorld, [x, y]: [i16; 2], cut: Tile) -> Harvest {
    let species = cut.block;
    let attachment = side_attachment(cut);
    let center = x + attachment;
    let mut ground = None;
    for row in (y..world.data.size[1]).map(|row| world.tile([center, row])) {
        let Some(tile) = row else { break };
        if tile.block != species || side_attachment(tile) != 0 {
            ground = tile.block;
            break;
        }
    }
    let wood = match (species, ground) {
        (Some(323), _) => 2504,
        (Some(634), _) => 5215,
        (_, Some(23 | 661)) => 619,
        (_, Some(199 | 662)) => 911,
        (_, Some(60)) => 620,
        (_, Some(109 | 492)) => 621,
        (_, Some(147)) => 2503,
        (_, Some(70)) => 183,
        _ => 9,
    };
    let mut tiles = vec![([x, y], cut)];
    if attachment == 0 {
        for row in (0..=y).rev() {
            if row != y {
                let Some(tile) = world.tile([x, row]) else {
                    break;
                };
                if tile.block != species || side_attachment(tile) != 0 {
                    break;
                }
                tiles.push(([x, row], tile));
            }
            for dx in [-1, 1] {
                let pos = [x + dx, row];
                if let Some(tile) = world.tile(pos)
                    && tile.block == species
                    && side_attachment(tile) == -dx
                {
                    tiles.push((pos, tile));
                }
            }
        }
    }
    let forest_crown = (species == Some(5) && ground == Some(2))
        .then(|| {
            tiles.iter().find_map(|&(point, tile)| {
                (side_attachment(tile) == 0 && tile.frame.is_some_and(|(x, y)| x >= 22 && y >= 198))
                    .then_some(point)
            })
        })
        .flatten();
    Harvest {
        tiles,
        wood,
        forest_crown,
    }
}
