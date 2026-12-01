//! Shared health for world-loaded enemies with verified classic stats.
use super::Roster;
use crate::terrain::LoadedWorld;
use bytes::BytesMut;
use std::collections::BTreeMap;
use terraria_protocol::{Error, NpcLife, NpcStrike, NpcSync, Packet};

pub(super) struct Enemy {
    sync: NpcSync,
    defense: i32,
    maximum: i32,
    life: i32,
}

impl Enemy {
    fn stats(kind: i32) -> Option<(i32, i32)> {
        match kind {
            1 => Some((25, 2)),
            244 => Some((400, 26)),
            _ => None,
        }
    }

    pub(super) fn load(world: &LoadedWorld) -> BTreeMap<u8, Self> {
        if world.data.game_mode != 0 {
            return BTreeMap::new();
        }
        world
            .saved_npcs()
            .iter()
            .enumerate()
            .filter_map(|(slot, saved)| {
                if saved.town.is_some() {
                    return None;
                }
                let (maximum, defense) = Self::stats(saved.kind)?;
                let npc = Self {
                    sync: NpcSync {
                        slot: slot as u8,
                        generation: 0,
                        position: saved.position,
                        velocity: [0.; 2],
                        target: 255,
                        right: false,
                        down: true,
                        sprite_right: false,
                        ai: [None; 4],
                        kind: saved.kind as i16,
                        scaled_players: None,
                        statue: false,
                        difficulty: None,
                        spawning: false,
                        shimmer: false,
                        life: NpcLife::Full,
                        release_owner: None,
                    },
                    defense,
                    maximum,
                    life: maximum,
                };
                Some((npc.sync.slot, npc))
            })
            .collect()
    }

    fn snapshot(&self) -> NpcSync {
        let life = Self::encode_life(self.life, self.maximum);
        NpcSync { life, ..self.sync }
    }

    fn encode_life(life: i32, maximum: i32) -> NpcLife {
        if life == maximum {
            NpcLife::Full
        } else if maximum <= i32::from(i8::MAX) {
            NpcLife::Byte(life as i8)
        } else if maximum <= i32::from(i16::MAX) {
            NpcLife::Short(life as i16)
        } else {
            NpcLife::Int(life)
        }
    }

    fn apply_hit(&mut self, strike: NpcStrike) {
        // Work in half-life points so a critical hit doubles before rounding.
        let damage = (2 * i32::from(strike.damage) - self.defense).max(2);
        let damage = if strike.critical { damage } else { damage / 2 };
        self.life = (self.life - damage).max(0);
    }
}

impl Roster {
    pub(super) fn strike_npc(&mut self, player: u8, mut strike: NpcStrike) -> Result<(), Error> {
        let Some(peer) = self.peers.get_mut(&player) else {
            return Ok(());
        };
        // Stock clients retire one predicted hit per acknowledgement.
        peer.queue(Packet::NpcDamageAck.encode()?);
        let Some(enemy) = self.enemies.get_mut(&strike.slot) else {
            return Ok(());
        };
        if strike.generation != enemy.sync.generation || peer.dead {
            return Ok(());
        }
        strike.damage = strike.damage.max(0);
        enemy.apply_hit(strike);
        let state = enemy.snapshot();
        if enemy.life == 0 {
            self.enemies.remove(&strike.slot);
            if let Some(world) = &self.world {
                world.saved_npc_killed(strike.slot);
            }
        }
        self.send(Some(player), Packet::NpcStrike(strike).encode()?);
        self.send(None, Packet::NpcSync(state).encode()?);
        Ok(())
    }

    pub(super) fn entry_enemies(&self) -> Vec<NpcSync> {
        self.enemies.values().map(Enemy::snapshot).collect()
    }

    pub(super) fn enemy_snapshot(
        &self,
        early: &[NpcSync],
        bytes: &mut BytesMut,
    ) -> Result<(), Error> {
        for &npc in early.iter().filter(|n| !self.enemies.contains_key(&n.slot)) {
            let Some((maximum, _)) = Enemy::stats(i32::from(npc.kind)) else {
                continue;
            };
            bytes.extend_from_slice(
                &Packet::NpcSync(NpcSync {
                    life: Enemy::encode_life(0, maximum),
                    ..npc
                })
                .encode()?,
            );
        }
        for npc in self.enemies.values() {
            bytes.extend_from_slice(&Packet::NpcSync(npc.snapshot()).encode()?);
        }
        Ok(())
    }
}
