//! Schedule terrain on the same output queue as live tile patches.
use super::{Outbound, Player};
use crate::terrain::LoadedWorld;
use terraria_protocol::{
    Error, Movement, NetworkText, Packet,
    section::{SECTION_HEIGHT, SECTION_WIDTH},
};

fn section_of_position([x, y]: [f32; 2]) -> [i32; 2] {
    [
        (x / 16.) as i32 / i32::from(SECTION_WIDTH),
        (y / 16.) as i32 / i32::from(SECTION_HEIGHT),
    ]
}

impl Player {
    pub(super) fn queue_section(
        &mut self,
        world: &LoadedWorld,
        index: [u16; 2],
    ) -> Result<(), Error> {
        if self.out.is_some() && world.contains(index) && !self.sections.contains(&index) {
            self.enqueue(Outbound::Section(world.section_snapshot(index)?));
            if self.out.is_some() {
                self.sections.insert(index);
            }
        }
        Ok(())
    }

    pub(super) fn update_movement(
        &mut self,
        world: Option<&LoadedWorld>,
        movement: Movement,
    ) -> Result<(), Error> {
        let previous = self.movement.replace(movement);
        let Some(world) = world.filter(|_| self.out.is_some()) else {
            return Ok(());
        };
        let [x, y] = section_of_position(movement.position);
        if previous.is_some_and(|previous| section_of_position(previous.position) == [x, y]) {
            return Ok(());
        }

        let mut missing = Vec::new();
        for sx in x - 1..=x + 1 {
            for sy in y - 1..=y + 1 {
                let (Ok(sx), Ok(sy)) = (u16::try_from(sx), u16::try_from(sy)) else {
                    continue;
                };
                let index = [sx, sy];
                if world.contains(index) && !self.sections.contains(&index) {
                    missing.push(index);
                }
            }
        }
        if !missing.is_empty() {
            self.queue(
                Packet::Status {
                    count: missing.len() as i32,
                    text: NetworkText::key("LegacyInterface.44"),
                    flags: 0,
                }
                .encode()?,
            );
            for index in missing {
                self.queue_section(world, index)?;
            }
        }
        Ok(())
    }
}
