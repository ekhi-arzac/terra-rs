//! The roster owns source and destination slots throughout chest transfers.
use super::{BTreeMap, BTreeSet, BytesMut, Equipment, Packet, ProtocolError, Roster};
use crate::terrain::LoadedWorld;
use terraria_protocol::ChestCraft;
use terraria_world::ChestStack;

impl Roster {
    pub(super) fn quick_stack(&mut self, slot: u8, slots: Vec<i16>) -> Result<(), ProtocolError> {
        let (Some(world), Some(actor)) = (self.world.clone(), self.peers.get(&slot)) else {
            return Ok(());
        };
        if actor.dead || actor.out.is_none() {
            return Ok(());
        }
        let mut seen = BTreeSet::new();
        let mut items = Vec::new();
        for inventory_slot in slots {
            if !(10..50).contains(&inventory_slot) && !(700..900).contains(&inventory_slot) {
                continue;
            }
            if seen.insert(inventory_slot) {
                let mut item = actor
                    .character
                    .equipment
                    .get(&inventory_slot)
                    .copied()
                    .unwrap_or(Equipment {
                        player: slot,
                        slot: inventory_slot,
                        item: 0,
                        stack: 0,
                        prefix: 0,
                        flags: 0,
                    });
                item.flags &= 1;
                items.push(item);
            }
        }
        let position = actor.movement.map_or_else(
            || world.data.spawn.map(|tile| f32::from(tile) * 16.),
            |movement| movement.position,
        );
        let occupied = self
            .peers
            .values()
            .filter_map(|player| player.chest)
            .collect();
        let changes = world.quick_stack(position, &actor.sections, &occupied, &mut items);

        self.publish_chest_items(&world, changes.chests)?;
        let mut reply = BytesMut::new();
        if !changes.blocked.is_empty() {
            reply.extend_from_slice(&Packet::QuickStackBlocked(changes.blocked).encode()?);
        }
        let mut visible = BytesMut::new();
        if let Some(actor) = self.peers.get_mut(&slot) {
            for mut item in items {
                if item.stack == 0 {
                    item.item = 0;
                    item.prefix = 0;
                    item.flags = 0;
                }
                reply.extend_from_slice(&Packet::Equipment(item).encode()?);
                item.flags &= 1;
                let inventory = &mut actor.character.equipment;
                let previous = if item.stack == 0 {
                    inventory.remove(&item.slot)
                } else {
                    inventory.insert(item.slot, item)
                };
                let changed = previous.map_or(item.stack != 0, |previous| previous != item);
                if changed {
                    visible.extend_from_slice(&Packet::Equipment(item).encode()?);
                }
            }
        }
        if !reply.is_empty()
            && let Some(actor) = self.peers.get_mut(&slot)
        {
            actor.queue(reply.freeze());
        }
        if !visible.is_empty() {
            self.send(Some(slot), visible.freeze());
        }
        Ok(())
    }

    pub(super) fn craft_from_chests(
        &mut self,
        slot: u8,
        request: ChestCraft,
    ) -> Result<(), ProtocolError> {
        let (Some(world), Some(actor)) = (self.world.clone(), self.peers.get(&slot)) else {
            return Ok(());
        };
        let position = actor.movement.map_or_else(
            || world.data.spawn.map(|tile| f32::from(tile) * 16.),
            |movement| movement.position,
        );
        let occupied = self
            .peers
            .iter()
            .filter(|&(&id, _)| id != slot)
            .filter_map(|(_, player)| player.chest)
            .collect();
        let changes = (!actor.dead)
            .then(|| world.craft_from_chests(position, &actor.sections, &occupied, &request))
            .flatten();
        let approved = changes.is_some();
        if let Some(changes) = changes {
            self.publish_chest_items(&world, changes)?;
        }
        if let Some(actor) = self.peers.get_mut(&slot) {
            actor.queue(Packet::ChestCraftResult(approved).encode()?);
        }
        Ok(())
    }

    fn publish_chest_items(
        &mut self,
        world: &LoadedWorld,
        changes: BTreeMap<(i16, u8), ChestStack>,
    ) -> Result<(), ProtocolError> {
        let mut by_section = BTreeMap::<_, BytesMut>::new();
        for ((chest, slot), item) in changes {
            if let Some(section) = world.chest_section(chest) {
                by_section.entry(section).or_default().extend_from_slice(
                    &Packet::ChestItem {
                        chest,
                        slot,
                        stack: item.stack,
                        prefix: item.prefix,
                        item: item.item,
                    }
                    .encode()?,
                );
            }
        }
        for (section, bytes) in by_section {
            self.send_section_update(section, None, bytes.freeze());
        }
        Ok(())
    }
}
