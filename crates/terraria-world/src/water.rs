use crate::{Liquid, Tile};

/// Water capacity in ordinary open cells, including inactive blocks and platforms.
pub fn open_water_amount(tile: Tile) -> Option<u8> {
    if tile.block.is_some_and(|block| block != 19) && tile.flags[2] & 4 == 0 {
        return None;
    }
    match tile.liquid {
        None => Some(0),
        Some((Liquid::Water, amount)) => Some(amount),
        _ => None,
    }
}
