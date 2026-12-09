//! Incremental liquid flow for open channels. Each step commits balanced transfers.
use super::LoadedWorld;
use bytes::{Bytes, BytesMut};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use terraria_protocol::{Error, LiquidUpdate, Packet};
use terraria_world::{Liquid, Tile, liquid_passable};

const CELLS_PER_TICK: usize = 192;
const LAVA_INTERVAL: u8 = 6;
const HONEY_INTERVAL: u8 = 11;

#[derive(Default)]
pub(super) struct LiquidQueue {
    waiting: VecDeque<[i16; 2]>,
    queued: BTreeSet<[i16; 2]>,
    next_saved_edge: usize,
    phase: u8,
}

impl LiquidQueue {
    fn is_idle(&self, saved_edges: usize) -> bool {
        self.waiting.is_empty() && self.next_saved_edge == saved_edges
    }

    pub(super) fn wake(&mut self, [x, y]: [i16; 2], [width, height]: [i16; 2]) {
        for pos @ [x, y] in [[x, y], [x, y - 1], [x, y + 1], [x - 1, y], [x + 1, y]] {
            if (0..width).contains(&x) && (0..height).contains(&y) {
                self.enqueue(pos);
            }
        }
    }

    fn enqueue(&mut self, pos: [i16; 2]) {
        if self.queued.insert(pos) {
            self.waiting.push_back(pos);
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

fn with_amount(mut tile: Tile, kind: Liquid, amount: u8) -> Tile {
    tile.liquid = (amount > 0).then_some((kind, amount));
    tile
}

fn available_amount(tile: Tile, kind: Liquid) -> Option<u8> {
    if !liquid_passable(tile) {
        return None;
    }
    match tile.liquid {
        None => Some(0),
        Some((existing, amount)) if existing == kind => Some(amount),
        _ => None,
    }
}

fn merge_block(upper: Liquid, lower: Liquid) -> Option<u16> {
    use Liquid::*;
    match (upper, lower) {
        (Water, Lava) | (Lava, Water) => Some(56),
        (Water, Honey) | (Honey, Water) => Some(229),
        (Honey, Lava) | (Lava, Honey) => Some(230),
        (Shimmer, other) | (other, Shimmer) if other != Shimmer => Some(659),
        _ => None,
    }
}

fn flow_from(
    point @ [x, y]: [i16; 2],
    source: Tile,
    kind: Liquid,
    amount: u8,
    tile_at: &mut impl FnMut([i16; 2]) -> Option<Tile>,
) -> Vec<([i16; 2], Tile)> {
    let below = [x, y + 1];
    if let Some(target) = tile_at(below) {
        if target.block.is_none()
            && let Some((lower, 1..=255)) = target.liquid
            && let Some(product) = merge_block(kind, lower)
        {
            let mut reaction = vec![(point, with_amount(source, kind, 0))];
            if amount >= 24 {
                let mut solid = LoadedWorld::with_block(target, Some(product));
                solid.liquid = None;
                reaction.push((below, solid));
            }
            return reaction;
        }
        if let Some(fill) = available_amount(target, kind).filter(|&fill| fill < u8::MAX) {
            let moved = amount.min(u8::MAX - fill);
            return vec![
                (point, with_amount(source, kind, amount - moved)),
                (below, with_amount(target, kind, fill + moved)),
            ];
        }
    }
    let mut row = [(point, source, amount); 3];
    let mut count = 1;
    for neighbor in [[x - 1, y], [x + 1, y]] {
        if let Some(tile) = tile_at(neighbor)
            && let Some(amount) = available_amount(tile, kind)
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
            (before != after).then_some((position, with_amount(tile, kind, after)))
        })
        .collect()
}

impl LoadedWorld {
    pub(crate) fn advance_liquids(&self) -> Result<BTreeMap<[u16; 2], Bytes>, Error> {
        let saved_edges = self.source.liquid_edges();
        if self
            .edits
            .read()
            .unwrap()
            .liquids
            .is_idle(saved_edges.len())
        {
            return Ok(BTreeMap::new());
        }
        let mut edits = self.edits.write().unwrap();
        let phase = edits.liquids.phase;
        edits.liquids.phase = (phase + 1) % (LAVA_INTERVAL * HONEY_INTERVAL);
        let work = edits.liquids.take_work(saved_edges);
        let mut original = HashMap::new();
        let mut staged = BTreeMap::new();
        for cell in work {
            let mut tile_at = |point| {
                staged.get(&point).copied().or_else(|| {
                    *original
                        .entry(point)
                        .or_insert_with(|| self.tile_at(point, &edits))
                })
            };
            let Some(tile) = tile_at(cell).filter(|&tile| liquid_passable(tile)) else {
                continue;
            };
            let Some((kind, amount @ 1..=255)) = tile.liquid else {
                continue;
            };
            let interval = match kind {
                Liquid::Lava => LAVA_INTERVAL,
                Liquid::Honey => HONEY_INTERVAL,
                _ => 1,
            };
            if !phase.is_multiple_of(interval) {
                edits.liquids.enqueue(cell);
                continue;
            }
            let transfers = flow_from(cell, tile, kind, amount, &mut tile_at);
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
            let before = original[&position].unwrap();
            if before.block != tile.block {
                patches.extend_from_slice(&Self::tile_patch(position, tile)?);
            } else if let Some((kind, amount)) = tile
                .liquid
                .or_else(|| before.liquid.map(|(kind, _)| (kind, 0)))
            {
                liquids.push(LiquidUpdate {
                    position,
                    kind,
                    amount,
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
        let (top, bottom) = (217, 240);
        let columns = [
            (2101, Liquid::Water),
            (2105, Liquid::Lava),
            (2109, Liquid::Honey),
            (2113, Liquid::Shimmer),
        ];
        let mut channel = BTreeMap::new();
        for (x, kind) in columns {
            for column in x - 1..=x + 1 {
                for y in top - 1..=bottom {
                    channel.insert(
                        [column, y],
                        Tile {
                            block: (column != x || y == bottom || y == top - 1).then_some(1),
                            liquid: ([column, y] == [x, top]).then_some((kind, 200)),
                            ..Tile::default()
                        },
                    );
                }
            }
        }
        let source = world.with_edits(&channel, &BTreeMap::new())?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("fall.wld");
        source.save(&path)?;
        let world = LoadedWorld::new(source)?;
        assert!(!world.advance_liquids()?.is_empty());
        assert!(world.save_changes(&path, &mut Checkpoint::default())?);
        let saved = World::load(&path)?;
        for (x, kind) in columns {
            assert_eq!(saved.tile(x as u32, top as u32)?.liquid, None);
            assert_eq!(
                saved.tile(x as u32, top as u32 + 1)?.liquid,
                Some((kind, 200))
            );
            assert_eq!(saved.tile(x as u32, bottom as u32 - 1)?.liquid, None);
        }
        let resumed = LoadedWorld::new(saved)?;
        for _ in 0..=(bottom - top) * i16::from(HONEY_INTERVAL) {
            resumed.advance_liquids()?;
        }
        for (x, kind) in columns {
            for row in top..bottom {
                let amount = (row == bottom - 1).then_some((kind, 200));
                assert_eq!(resumed.tile([x, row]).unwrap().liquid, amount);
            }
        }
        assert!(resumed.advance_liquids()?.is_empty());
        Ok(())
    }
}
