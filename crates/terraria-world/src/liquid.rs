use crate::Tile;

/// Ordinary flow can use open cells, platforms, pump footprints and inactive blocks.
pub fn liquid_passable(tile: Tile) -> bool {
    tile.block
        .is_none_or(|block| matches!(block, 19 | 142 | 143))
        || tile.flags[2] & 4 != 0
}
