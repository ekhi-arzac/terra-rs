//! Commit lock frame changes before publishing them to subscribed players.
use super::{BytesMut, ContainerLayout, Door, LoadedWorld, Packet, ProtocolError, Roster};
use crate::stations::Cells;
use terraria_protocol::LockAction;

fn chest_frames(world: &LoadedWorld, position: [i16; 2], locked: bool) -> Option<(Cells, bool)> {
    let layout = ContainerLayout::locate(world, position)?;
    if layout.origin != position || world.chest_at(position).is_none() {
        return None;
    }
    let mut cells = layout.cells(world)?;
    let defeated_plantera = world.data.progression[0] & 0x80 != 0;
    let next = layout
        .lock_transition(locked, defeated_plantera)
        .filter(|_| {
            cells.iter().all(|&(position, tile)| {
                tile.block == Some(layout.kind.block())
                    && tile.frame == Some(layout.frame(position))
            })
        });
    if let Some(next) = next {
        for (position, tile) in &mut cells {
            tile.frame = Some(next.frame(*position));
        }
    }
    Some((cells, next.is_some()))
}

impl Roster {
    pub(super) fn tile_lock(
        &mut self,
        slot: u8,
        action: LockAction,
        position: [i16; 2],
    ) -> Result<(), ProtocolError> {
        let Some(world) = self.world.clone() else {
            return Ok(());
        };
        let outcome = match action {
            LockAction::LockChest | LockAction::UnlockChest => {
                chest_frames(&world, position, action == LockAction::LockChest)
            }
            LockAction::UnlockDoor => world.tile(position).and_then(|tile| {
                let door = Door::locate(&world, position, tile)?;
                let mut cells = door.footprint(&world)?;
                let changed = door.unlock(&mut cells);
                Some((cells, changed))
            }),
        };
        let Some((cells, changed)) = outcome else {
            return Ok(());
        };
        let Some(actor) = self.peers.get_mut(&slot) else {
            return Ok(());
        };
        if !cells
            .iter()
            .all(|&(pos, _)| actor.sections.contains(&LoadedWorld::section_at(pos)))
        {
            return Ok(());
        }
        let (bounds, patch) = world.footprint_patch(&cells)?;
        if changed {
            let mut update = BytesMut::new();
            update.extend_from_slice(&Packet::TileLock { action, position }.encode()?);
            update.extend_from_slice(&patch);
            world.commit_tiles(&cells, Some(bounds));
            actor.queue(patch);
            self.send_footprint(&cells, Some(slot), update.freeze());
        } else {
            actor.queue(patch);
        }
        Ok(())
    }
}
