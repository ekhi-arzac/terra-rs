use super::{BytesMut, LoadedWorld, ProtocolError, Roster, SignLayout};
use crate::terrain::signs::break_packet;
use terraria_world::Tile;

impl Roster {
    pub(super) fn place_sign(
        &mut self,
        slot: u8,
        anchor: [i16; 2],
        style: i16,
        alternate: u8,
    ) -> Result<(), ProtocolError> {
        let Some(world) = self.world.clone() else {
            return Ok(());
        };
        let Some(peer) = self.peers.get_mut(&slot) else {
            return Ok(());
        };
        let Some(sign) = SignLayout::placement(anchor, style, alternate) else {
            return Ok(());
        };
        let Some(before) = sign.cells(&world) else {
            return Ok(());
        };
        if before
            .iter()
            .all(|&(pos, _)| peer.sections.contains(&LoadedWorld::section_at(pos)))
            && let Some(cells) = sign.place(&world, &before)
        {
            self.publish_footprint(&world, &cells)?;
        } else {
            peer.queue(world.footprint_patch(&before)?.1);
        }
        Ok(())
    }

    pub(super) fn publish_sign_removal(
        &mut self,
        world: &LoadedWorld,
        positions: &[[i16; 2]],
        tiles: &[([i16; 2], Tile)],
    ) -> Result<(), ProtocolError> {
        let (bounds, patch) = world.footprint_patch(tiles)?;
        let mut batch = BytesMut::new();
        for &position in positions {
            batch.extend_from_slice(&break_packet(position).encode()?);
        }
        batch.extend_from_slice(&patch);
        world.remove_signs(positions, tiles, bounds);
        self.send_footprint(tiles, None, batch.freeze());
        Ok(())
    }
}
