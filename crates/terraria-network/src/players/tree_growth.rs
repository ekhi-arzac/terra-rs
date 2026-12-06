use super::{Roster, projectiles::removal};
use crate::{terrain::LoadedWorld, trees};
use bytes::BytesMut;
use std::collections::BTreeSet;
use terraria_protocol::Error;

impl Roster {
    pub(super) fn plant_sapling(
        &mut self,
        player: u8,
        world: &LoadedWorld,
        base: [i16; 2],
        style: u8,
    ) -> Result<(), Error> {
        if style == 0
            && let Some(cells) =
                trees::planting(world, base, 18 * self.plant_random.next_below(3) as i16)
        {
            return self.publish_footprint(world, &cells);
        }
        let Some(peer) = self.peers.get_mut(&player) else {
            return Ok(());
        };
        let mut correction = BytesMut::new();
        for position in [base, [base[0], base[1].saturating_sub(1)]] {
            if let Some(tile) = world.tile(position) {
                correction.extend_from_slice(&LoadedWorld::tile_patch(position, tile)?);
            }
        }
        if !correction.is_empty() {
            peer.queue(correction.freeze());
        }
        Ok(())
    }

    pub(super) fn advance_tree_growth(&mut self, world: &LoadedWorld) -> Result<(), Error> {
        let mut candidates: BTreeSet<_> = world
            .sample_forest_growth(&mut self.plant_random)
            .into_iter()
            .collect();
        let mut expired = Vec::new();
        for (&key, shot) in &mut self.projectiles {
            if shot.kind != trees::FERTILIZER {
                continue;
            }
            let age = shot.ai[0].unwrap_or_default() + 1.;
            if age >= 180. {
                expired.push(key);
                continue;
            }
            shot.ai[0] = Some(age);
            world.fertilizer_targets(shot.position, &mut candidates);
            for axis in 0..2 {
                shot.velocity[axis] *= 0.95;
                shot.position[axis] += shot.velocity[axis];
            }
        }
        for key in expired {
            if let Some(shot) = self.projectiles.remove(&key) {
                self.send(None, removal(shot).encode()?);
            }
        }
        for base in candidates {
            if let Some(changes) = trees::mature(world, base, &mut self.plant_random) {
                self.publish_footprint(world, &changes)?;
            }
        }
        Ok(())
    }
}
