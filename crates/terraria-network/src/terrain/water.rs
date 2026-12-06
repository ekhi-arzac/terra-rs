//! Incremental water flow for open channels. Each step commits balanced transfers.
use super::LoadedWorld;
use bytes::{Bytes, BytesMut};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use terraria_protocol::{Error, LiquidUpdate, Packet};
use terraria_world::{Liquid, Tile, open_water_amount};

const CELLS_PER_TICK: usize = 192;
const OBSIDIAN: u16 = 56;

#[derive(Default)]
pub(super) struct WaterQueue {
    waiting: VecDeque<[i16; 2]>,
    queued: BTreeSet<[i16; 2]>,
    next_saved_edge: usize,
}

impl WaterQueue {
    fn is_idle(&self, saved_edges: usize) -> bool {
        self.waiting.is_empty() && self.next_saved_edge == saved_edges
    }

    pub(super) fn wake(&mut self, [x, y]: [i16; 2], [width, height]: [i16; 2]) {
        for pos @ [x, y] in [[x, y], [x, y - 1], [x, y + 1], [x - 1, y], [x + 1, y]] {
            if (0..width).contains(&x) && (0..height).contains(&y) && self.queued.insert(pos) {
                self.waiting.push_back(pos);
            }
        }
    }

    fn take_work(&mut self, saved_edges: &[[i16; 2]]) -> Vec<[i16; 2]> {
        let count = self.waiting.len().min(CELLS_PER_TICK);
        let mut work: Vec<_> = self.waiting.drain(..count).collect();
        for pos in &work {
            self.queued.remove(pos);
        }
        let end = (self.next_saved_edge + CELLS_PER_TICK - count).min(saved_edges.len());
        work.extend_from_slice(&saved_edges[self.next_saved_edge..end]);
        self.next_saved_edge = end;
        work
    }
}

fn with_amount(mut tile: Tile, amount: u8) -> Tile {
    tile.liquid = (amount > 0).then_some((Liquid::Water, amount));
    tile
}

fn flow_from(
    point @ [x, y]: [i16; 2],
    tile_at: &mut impl FnMut([i16; 2]) -> Option<Tile>,
) -> Vec<([i16; 2], Tile)> {
    let Some(source) = tile_at(point) else {
        return Vec::new();
    };
    let Some(amount) = open_water_amount(source).filter(|&amount| amount > 0) else {
        return Vec::new();
    };
    let below = [x, y + 1];
    if let Some(target) = tile_at(below) {
        if target.block.is_none() && matches!(target.liquid, Some((Liquid::Lava, 1..=255))) {
            let mut reaction = vec![(point, with_amount(source, 0))];
            if amount >= 24 {
                let mut obsidian = LoadedWorld::with_block(target, Some(OBSIDIAN));
                obsidian.liquid = None;
                reaction.push((below, obsidian));
            }
            return reaction;
        }
        if let Some(fill) = open_water_amount(target).filter(|&fill| fill < u8::MAX) {
            let moved = amount.min(u8::MAX - fill);
            return vec![
                (point, with_amount(source, amount - moved)),
                (below, with_amount(target, fill + moved)),
            ];
        }
    }
    let mut row = [(point, source, amount); 3];
    let mut count = 1;
    for neighbor in [[x - 1, y], [x + 1, y]] {
        if let Some(tile) = tile_at(neighbor)
            && let Some(amount) = open_water_amount(tile)
        {
            row[count] = (neighbor, tile, amount);
            count += 1;
        }
    }
    let row = &row[..count];
    let (mut minimum, mut maximum, mut sum) = (amount, amount, 0u16);
    for &(_, _, amount) in row {
        minimum = minimum.min(amount);
        maximum = maximum.max(amount);
        sum += u16::from(amount);
    }
    if maximum - minimum <= 1 {
        return Vec::new();
    }
    let average = (sum / count as u16) as u8;
    let remainder = (sum % count as u16) as usize;
    row.iter()
        .enumerate()
        .filter_map(|(index, &(position, tile, before))| {
            let after = average + u8::from(index < remainder);
            (before != after).then_some((position, with_amount(tile, after)))
        })
        .collect()
}

impl LoadedWorld {
    pub(crate) fn advance_water(&self) -> Result<BTreeMap<[u16; 2], Bytes>, Error> {
        let saved_edges = self.source.water_edges();
        if self.edits.read().unwrap().water.is_idle(saved_edges.len()) {
            return Ok(BTreeMap::new());
        }
        let mut edits = self.edits.write().unwrap();
        let work = edits.water.take_work(saved_edges);
        let mut original = HashMap::new();
        let mut staged = BTreeMap::new();
        for cell in work {
            let transfers = flow_from(cell, &mut |point| {
                staged.get(&point).copied().or_else(|| {
                    *original
                        .entry(point)
                        .or_insert_with(|| self.tile_at(point, &edits))
                })
            });
            staged.extend(transfers);
        }
        let changes: Vec<_> = staged
            .into_iter()
            .filter(|&(point, tile)| original.get(&point).copied().flatten() != Some(tile))
            .collect();
        if changes.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut batches = BTreeMap::<_, (BytesMut, Vec<LiquidUpdate>)>::new();
        for &(position, tile) in &changes {
            let (patches, liquids) = batches.entry(Self::section_at(position)).or_default();
            if original
                .get(&position)
                .copied()
                .flatten()
                .is_some_and(|before| before.block != tile.block)
            {
                patches.extend_from_slice(&Self::tile_patch(position, tile)?);
            } else {
                liquids.push(LiquidUpdate {
                    position,
                    kind: Liquid::Water,
                    amount: tile.liquid.map_or(0, |(_, amount)| amount),
                });
            }
        }
        let mut packets = BTreeMap::new();
        for (section, (mut patches, liquids)) in batches {
            if !liquids.is_empty() {
                patches.extend_from_slice(&Packet::LiquidBatch(liquids).encode()?);
            }
            packets.insert(section, patches.freeze());
        }
        self.record_tiles(&mut edits, &changes, None);
        Ok(packets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Error as ServerError, terrain::Checkpoint};
    use terraria_world::World;

    #[test]
    fn a_checkpoint_mid_fall_resumes_flow_and_preserves_volume() -> Result<(), ServerError> {
        let world =
            World::parse(include_bytes!("../../../../docs/fixtures/entry-326.wld").to_vec())?;
        let (x, top, bottom) = (2101, 217, 240);
        let mut channel = BTreeMap::new();
        for column in x - 1..=x + 1 {
            for y in top - 1..=bottom {
                channel.insert(
                    [column, y],
                    Tile {
                        block: (column != x || y == bottom || y == top - 1).then_some(1),
                        liquid: ([column, y] == [x, top]).then_some((Liquid::Water, 200)),
                        ..Tile::default()
                    },
                );
            }
        }
        let source = world.with_edits(&channel, &BTreeMap::new())?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("fall.wld");
        source.save(&path)?;
        let world = LoadedWorld::new(source)?;
        assert!(!world.advance_water()?.is_empty());
        assert!(world.save_changes(&path, &mut Checkpoint::default())?);
        let saved = World::load(&path)?;
        assert_eq!(saved.tile(x as u32, top as u32)?.liquid, None);
        assert_eq!(saved.tile(x as u32, bottom as u32 - 1)?.liquid, None);
        let resumed = LoadedWorld::new(saved)?;
        for _ in top..=bottom {
            resumed.advance_water()?;
        }
        for row in top..bottom {
            let amount = (row == bottom - 1).then_some((Liquid::Water, 200));
            assert_eq!(resumed.tile([x, row]).unwrap().liquid, amount);
        }
        assert!(resumed.advance_water()?.is_empty());
        Ok(())
    }
}
