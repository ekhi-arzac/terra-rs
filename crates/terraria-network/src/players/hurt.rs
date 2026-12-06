//! Keep the roster health current between hurt reports and the victim's upload.
use super::{Player, Roster};
use terraria_protocol::{Error, Packet, PlayerHurt};

pub(super) fn spawn_protection(context: u8, pvp_death: bool) -> [u16; 7] {
    let mut cooldowns = [0; 7];
    cooldowns[0] = match (pvp_death, context) {
        (true, _) => 300,
        (false, 0) => 180,
        (false, _) => 60,
    };
    cooldowns
}

impl Player {
    fn project_hurt_life(&mut self, hurt: &PlayerHurt) {
        // An equipped or buffed player can apply modifiers the roster does not have.
        if self.dead
            || !self.character.buffs.is_empty()
            || self.character.equipment.range(59..69).next().is_some()
            || self
                .movement
                .is_some_and(|movement| movement.mount.is_some())
        {
            return;
        }
        let Some(life) = &mut self.character.life else {
            return;
        };
        let cooldown = &mut self.hurt_cooldowns[(hurt.immunity_slot + 1) as usize];
        if life.current > 0 && (!hurt.pvp || *cooldown == 0) {
            life.current = life.current.saturating_sub(hurt.damage).max(0);
            *cooldown = match (hurt.pvp, hurt.damage) {
                (true, _) => 8,
                (false, 1) => 20,
                (false, _) => 40,
            };
        }
    }
}

impl Roster {
    pub(super) fn player_hurt(&mut self, sender: u8, mut hurt: PlayerHurt) -> Result<(), Error> {
        let Some(source) = self.peers.get(&sender) else {
            return Ok(());
        };
        let hostile = source.hostile;
        let Some(target) = self.peers.get_mut(&hurt.player) else {
            return Ok(());
        };
        if hurt.player != sender {
            if !hostile || !target.hostile {
                return Ok(());
            }
            hurt.reason.player = Some(i16::from(sender));
            hurt.pvp = true;
        }
        // The local client sends its pre-hit life before non-PvP hurt reports.
        // It has already applied its immunity check, so the roster applies each report.
        if (!hurt.pvp || hurt.player != sender)
            && self
                .world
                .as_ref()
                .is_some_and(|world| world.data.game_mode != 3)
        {
            target.project_hurt_life(&hurt);
        }
        self.send(Some(sender), Packet::PlayerHurt(hurt).encode()?);
        Ok(())
    }
}
