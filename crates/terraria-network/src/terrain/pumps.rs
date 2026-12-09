use super::{LoadedWorld, WorldEdits, wiring::INACTIVE};
use std::collections::{BTreeMap, BTreeSet};
use terraria_world::Tile;

pub(crate) const INLET: u16 = 142;
pub(crate) const OUTLET: u16 = 143;
const MAX_CELLS: usize = 19;

#[derive(Default)]
pub(super) struct PumpPulse {
    inlets: Vec<[i16; 2]>,
    outlets: Vec<[i16; 2]>,
    seen: BTreeSet<[i16; 2]>,
}

impl PumpPulse {
    pub(super) fn visit(
        &mut self,
        [x, y]: [i16; 2],
        tile: Tile,
        world: &LoadedWorld,
        edits: &WorldEdits,
    ) {
        let cells = match tile.block {
            Some(INLET) => &mut self.inlets,
            Some(OUTLET) => &mut self.outlets,
            _ => return,
        };
        let Some((frame_x @ (0 | 18 | 36 | 54), frame_y @ (0 | 18))) = tile.frame else {
            return;
        };
        let style = frame_x / 36 * 36;
        let origin @ [x, y] = [x - (frame_x - style) / 18, y - frame_y / 18];
        if cells.len() == MAX_CELLS || !self.seen.insert(origin) {
            return;
        }
        let footprint = [[x, y + 1], [x + 1, y + 1], [x, y], [x + 1, y]];
        if footprint.iter().all(|&pos @ [px, py]| {
            world.tile_at(pos, edits).is_some_and(|part| {
                part.block == tile.block
                    && part.flags[2] & INACTIVE == 0
                    && part.frame == Some((style + (px - x) * 18, (py - y) * 18))
            })
        }) {
            cells.extend(footprint.into_iter().take(MAX_CELLS - cells.len()));
        }
    }

    pub(super) fn transfer(
        self,
        world: &LoadedWorld,
        edits: &WorldEdits,
        changes: &mut BTreeMap<[i16; 2], Tile>,
    ) {
        for inlet in self.inlets {
            let Some(mut source) = pending_tile(world, edits, changes, inlet) else {
                continue;
            };
            let Some((kind, mut left @ 1..=255)) = source.liquid else {
                continue;
            };
            let initial = left;
            for &outlet in &self.outlets {
                let Some(mut target) = pending_tile(world, edits, changes, outlet) else {
                    continue;
                };
                let filled = match target.liquid {
                    None => 0,
                    Some((other, amount)) if other == kind => amount,
                    _ => continue,
                };
                let moved = left.min(u8::MAX - filled);
                if moved == 0 {
                    continue;
                }
                target.liquid = Some((kind, filled + moved));
                changes.insert(outlet, target);
                left -= moved;
                if left == 0 {
                    break;
                }
            }
            if left != initial {
                source.liquid = (left > 0).then_some((kind, left));
                changes.insert(inlet, source);
            }
        }
    }
}

fn pending_tile(
    world: &LoadedWorld,
    edits: &WorldEdits,
    changes: &BTreeMap<[i16; 2], Tile>,
    pos: [i16; 2],
) -> Option<Tile> {
    changes
        .get(&pos)
        .copied()
        .or_else(|| world.tile_at(pos, edits))
}
