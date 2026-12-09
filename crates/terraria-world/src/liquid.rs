use crate::Tile;

/// Ordinary flow can use open cells, platforms and inactive blocks.
pub fn liquid_passable(tile: Tile) -> bool {
    tile.block.is_none_or(|block| block == 19) || tile.flags[2] & 4 != 0
}
