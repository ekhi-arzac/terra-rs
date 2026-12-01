//! Shared combat and movement for world-loaded enemies with verified classic stats.
use super::Roster;
use crate::collision::{SampleTile, TILE_SIZE, contact};
use crate::terrain::LoadedWorld;
use bytes::BytesMut;
use std::collections::BTreeMap;
use terraria_protocol::{DroppedItem, Error, NEW_ITEM, NpcLife, NpcStrike, NpcSync, Packet};
use terraria_world::WorldRandom;

pub(super) struct Enemy {
    sync: NpcSync,
    stats: Stats,
    life: i32,
    resting_revision: Option<u64>,
    ticks_until_sync: u8,
}

struct Stats {
    size: [f32; 2],
    defense: i32,
    maximum: i32,
    knockback: f32,
}

impl Enemy {
    fn stats(kind: i32) -> Option<Stats> {
        Some(match kind {
            1 => Stats {
                size: [24., 18.],
                maximum: 25,
                defense: 2,
                knockback: 1.,
            },
            244 => Stats {
                size: [60., 42.],
                maximum: 400,
                defense: 26,
                knockback: 0.3,
            },
            _ => return None,
        })
    }

    pub(super) fn load(world: &LoadedWorld) -> BTreeMap<u8, Self> {
        if world.data.game_mode != 0 {
            return BTreeMap::new();
        }
        let bounds = world.data.size.map(|size| f32::from(size) * TILE_SIZE);
        world
            .saved_npcs()
            .iter()
            .enumerate()
            .filter_map(|(slot, saved)| {
                if saved.town.is_some() {
                    return None;
                }
                let stats = Self::stats(saved.kind)?;
                if (0..2).any(|axis| {
                    !(0. ..=bounds[axis] - stats.size[axis]).contains(&saved.position[axis])
                }) {
                    return None;
                }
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
                    life: stats.maximum,
                    stats,
                    resting_revision: None,
                    ticks_until_sync: 0,
                };
                Some((npc.sync.slot, npc))
            })
            .collect()
    }

    fn snapshot(&self) -> NpcSync {
        let life = Self::encode_life(self.life, self.stats.maximum);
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
        let damage = (2 * i32::from(strike.damage) - self.stats.defense).max(2);
        let damage = if strike.critical { damage } else { damage / 2 };
        self.life = (self.life - damage).max(0);
        if strike.knockback > 0. && self.life > 0 {
            self.apply_knockback(strike, damage);
            self.resting_revision = None;
        }
    }

    fn loot(&self, random: &mut WorldRandom) -> Vec<DroppedItem> {
        let rules: &[(i16, i16, i16)] = match self.sync.kind {
            1 => &[(23, 1, 2)],
            244 => &[(23, 1, 20), (662, 30, 60)],
            _ => return Vec::new(),
        };
        let position = std::array::from_fn(|axis| {
            self.sync.position[axis].trunc() + self.stats.size[axis] / 2. - TILE_SIZE / 2.
        });
        rules
            .iter()
            .map(|&(item, minimum, maximum)| DroppedItem {
                slot: NEW_ITEM,
                position,
                velocity: [
                    (f32::from(random.next_below(61)) - 30.) * 0.1,
                    (f32::from(random.next_below(25)) - 40.) * 0.1,
                ],
                stack: minimum + random.next_below((maximum - minimum + 1) as u16) as i16,
                prefix: 0,
                ownership: 0,
                item,
                shimmer: None,
                enemy_delay: None,
            })
            .collect()
    }

    fn apply_knockback(&mut self, strike: NpcStrike, damage: i32) {
        let resistance = self.stats.knockback;
        let mut force = strike.knockback * resistance;
        for (limit, scale) in [(8., 0.9), (10., 0.8), (12., 0.7), (14., 0.6)] {
            if force > limit {
                force = limit + (force - limit) * scale;
            }
        }
        let force = force.min(16.) * if strike.critical { 1.4 } else { 1. };
        let direction = f32::from(strike.direction);
        let [vx, vy] = &mut self.sync.velocity;
        if damage * 10 > self.stats.maximum {
            let forward = *vx * direction;
            if direction != 0. && forward < force {
                let impulse = if forward < 0. { 2. * force } else { force };
                *vx = (forward + impulse).min(force) * direction;
            }
            let lift = -0.75 * force;
            if *vy > lift {
                *vy = (*vy + lift).max(lift);
            }
        } else {
            *vx = force * direction * resistance;
            *vy = -0.75 * force * resistance;
        }
    }

    fn advance(
        &mut self,
        revision: u64,
        world_size: [i16; 2],
        surface: f64,
        tile_at: &mut SampleTile<'_>,
    ) -> bool {
        if self.resting_revision == Some(revision) {
            return false;
        }
        let world_width = f32::from(world_size[0]) / 4200.;
        let altitude = self.sync.position[1] / TILE_SIZE - (60. + 10. * world_width.powi(2));
        let gravity = (f64::from(altitude) / (surface / 6.).max(1.)).clamp(0.25, 1.) as f32 * 0.3;
        let previous_position = self.sync.position;
        let previous_velocity = self.sync.velocity;
        self.sync.velocity[1] = (self.sync.velocity[1] + gravity).min(10.);
        for (axis, tiles) in world_size.into_iter().enumerate() {
            let limit = (f32::from(tiles) * TILE_SIZE - self.stats.size[axis]).max(0.);
            let desired = self.sync.position[axis] + self.sync.velocity[axis];
            let target = desired.clamp(0., limit);
            let hit = contact(self.sync.position, self.stats.size, axis, target, tile_at);
            self.sync.position[axis] = hit.unwrap_or(target);
            if hit.is_some() || desired != target {
                self.sync.velocity[axis] = 0.;
            }
        }
        if previous_velocity[1] >= 0. && self.sync.velocity[1] == 0. {
            let vx = &mut self.sync.velocity[0];
            *vx *= 0.8;
            if vx.abs() < 0.1 {
                *vx = 0.;
            }
        }
        let stopped = self.sync.velocity == [0.; 2];
        if stopped {
            self.resting_revision = Some(revision);
        }
        let changed =
            self.sync.position != previous_position || self.sync.velocity != previous_velocity;
        self.ticks_until_sync = self.ticks_until_sync.saturating_sub(1);
        if changed && (stopped || self.ticks_until_sync == 0) {
            self.ticks_until_sync = 8;
            return true;
        }
        false
    }
}

impl Roster {
    pub(super) fn advance_enemies(&mut self, world: &LoadedWorld) -> Result<(), Error> {
        let mut batch = BytesMut::new();
        let mut positions = Vec::new();
        world.with_tile_cache(|revision, tile_at| {
            for enemy in self.enemies.values_mut() {
                let before = enemy.sync.position;
                if enemy.advance(revision, world.data.size, world.surface(), tile_at) {
                    batch.extend_from_slice(&Packet::NpcSync(enemy.snapshot()).encode()?);
                }
                if enemy.sync.position != before {
                    positions.push((enemy.sync.slot, Some(enemy.sync.position)));
                }
            }
            Ok::<_, Error>(())
        })?;
        world.update_saved_npcs(&positions);
        if !batch.is_empty() {
            self.send(None, batch.freeze());
        }
        Ok(())
    }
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
            let loot = enemy.loot(&mut self.loot_random);
            self.enemies.remove(&strike.slot);
            if let Some(world) = &self.world {
                world.saved_npc_killed(strike.slot);
            }
            for drop in loot {
                self.spawn_drop(player, drop)?;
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
            let Some(stats) = Enemy::stats(i32::from(npc.kind)) else {
                continue;
            };
            bytes.extend_from_slice(
                &Packet::NpcSync(NpcSync {
                    life: Enemy::encode_life(0, stats.maximum),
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
