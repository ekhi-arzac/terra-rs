//! Shared combat and movement for supported Classic enemies.
mod hopping;
mod spawning;
use super::{Player, Roster};
use crate::collision::{SampleTile, TILE_SIZE, contact};
use crate::terrain::LoadedWorld;
use bytes::BytesMut;
use std::collections::BTreeMap;
use terraria_protocol::{
    DroppedItem, Error, MAX_NPCS, NEW_ITEM, NpcLife, NpcStrike, NpcSync, Packet,
};
use terraria_world::WorldRandom;

pub(super) struct Enemy {
    sync: NpcSync,
    stats: Stats,
    life: i32,
    resting_revision: Option<u64>,
    ticks_until_sync: u8,
    origin: Origin,
}

enum Origin {
    Saved,
    Natural { time_left: u16, hops: hopping::Hops },
}

struct Stats {
    name: &'static str,
    size: [f32; 2],
    defense: i32,
    maximum: i32,
    knockback: f32,
}

impl Enemy {
    fn stats(kind: i32) -> Option<Stats> {
        Some(match kind {
            1 => Stats {
                name: "NPCName.BlueSlime",
                size: [24., 18.],
                maximum: 25,
                defense: 2,
                knockback: 1.,
            },
            -3 => Stats {
                name: "NPCName.GreenSlime",
                size: [21., 16.],
                maximum: 14,
                defense: 0,
                knockback: 1.2,
            },
            244 => Stats {
                name: "NPCName.RainbowSlime",
                size: [60., 42.],
                maximum: 400,
                defense: 26,
                knockback: 0.3,
            },
            _ => return None,
        })
    }

    fn new(slot: u8, kind: i16, position: [f32; 2], stats: Stats, origin: Origin) -> Self {
        Self {
            sync: NpcSync {
                slot,
                generation: 0,
                position,
                velocity: [0.; 2],
                target: 255,
                right: false,
                down: true,
                sprite_right: false,
                ai: [None; 4],
                kind,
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
            origin,
        }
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
                let npc = Self::new(
                    slot as u8,
                    saved.kind as i16,
                    saved.position,
                    stats,
                    Origin::Saved,
                );
                Some((npc.sync.slot, npc))
            })
            .collect()
    }

    fn snapshot(&self) -> NpcSync {
        let life = Self::encode_life(self.life, self.stats.maximum);
        let mut sync = NpcSync { life, ..self.sync };
        if let Origin::Natural { hops, .. } = &self.origin {
            hops.snapshot(&mut sync);
        }
        sync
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
            -3 | 1 => &[(23, 1, 2)],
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
        world: &LoadedWorld,
        daytime: bool,
        players: &[(u8, [f32; 2])],
        tile_at: &mut SampleTile<'_>,
    ) -> bool {
        let world_size = world.data.size;
        let surface = world.surface();
        let still_supported = self.resting_revision == Some(revision);
        let mut jumped = false;
        if let Origin::Natural { hops, .. } = &mut self.origin {
            let position = self.sync.position;
            let grounded = still_supported
                || (self.sync.velocity[1] == 0.
                    && contact(position, self.stats.size, 1, position[1] + 0.5, tile_at).is_some());
            let aggressive = self.life < self.stats.maximum
                || !daytime
                || f64::from(position[1]) > surface * f64::from(TILE_SIZE);
            let nearest = if aggressive && grounded {
                nearest_player(players, position, self.stats.size)
            } else {
                None
            };
            jumped = hops.tick(&mut self.sync, grounded, aggressive, nearest);
        }
        if still_supported && !jumped {
            return false;
        }
        let world_width = f32::from(world_size[0]) / 4200.;
        let altitude = self.sync.position[1] / TILE_SIZE - (60. + 10. * world_width.powi(2));
        let gravity = (f64::from(altitude) / (surface / 6.).max(1.)).clamp(0.25, 1.) as f32 * 0.3;
        let previous_position = self.sync.position;
        let previous_velocity = self.sync.velocity;
        self.sync.velocity[1] = (self.sync.velocity[1] + gravity).min(10.);
        let mut grounded = false;
        for (axis, tiles) in world_size.into_iter().enumerate() {
            let limit = (f32::from(tiles) * TILE_SIZE - self.stats.size[axis]).max(0.);
            let desired = self.sync.position[axis] + self.sync.velocity[axis];
            let target = desired.clamp(0., limit);
            let hit = contact(self.sync.position, self.stats.size, axis, target, tile_at);
            self.sync.position[axis] = hit.unwrap_or(target);
            if hit.is_some() || desired != target {
                grounded |= axis == 1 && self.sync.velocity[1] > 0.;
                self.sync.velocity[axis] = 0.;
            }
        }
        if grounded {
            let vx = &mut self.sync.velocity[0];
            *vx *= 0.8;
            if vx.abs() < 0.1 {
                *vx = 0.;
            }
        }
        let stopped = self.sync.velocity == [0.; 2];
        self.resting_revision = (grounded && stopped).then_some(revision);
        let changed =
            self.sync.position != previous_position || self.sync.velocity != previous_velocity;
        self.ticks_until_sync = self.ticks_until_sync.saturating_sub(1);
        if jumped || (changed && (stopped || self.ticks_until_sync == 0)) {
            self.ticks_until_sync = 8;
            return true;
        }
        false
    }
}

fn nearest_player(
    players: &[(u8, [f32; 2])],
    position: [f32; 2],
    size: [f32; 2],
) -> Option<(u8, bool)> {
    let mid = [position[0] + size[0] / 2., position[1] + size[1] / 2.];
    players
        .iter()
        .copied()
        .filter(|&(_, center)| spawning::nearby(center, mid))
        .min_by(|&(_, a), &(_, b)| {
            let distance = |p: [f32; 2]| (p[0] - mid[0]).abs() + (p[1] - mid[1]).abs();
            distance(a).total_cmp(&distance(b))
        })
        .map(|(player, center)| (player, center[0] >= mid[0]))
}

impl Player {
    fn center_for_npcs(&self, world: &LoadedWorld) -> [f32; 2] {
        self.movement.map_or_else(
            || {
                let spawn = self
                    .character
                    .spawn
                    .map(|spawn| spawn.point)
                    .filter(|&[x, y]| {
                        (0..world.data.size[0]).contains(&x) && (0..world.data.size[1]).contains(&y)
                    })
                    .unwrap_or(world.data.spawn);
                [
                    f32::from(spawn[0]) * TILE_SIZE + 8.,
                    f32::from(spawn[1]) * TILE_SIZE - 21.,
                ]
            },
            |m| [m.position[0] + 10., m.position[1] + 21.],
        )
    }
}

impl Roster {
    pub(super) fn spawn_surface_enemy(&mut self, world: &LoadedWorld) -> Result<(), Error> {
        if !world.can_spawn_surface_slimes() {
            return Ok(());
        }
        let Some(slot) = (world.saved_npcs().len() as u8..MAX_NPCS)
            .find(|slot| !self.enemies.contains_key(slot))
        else {
            return Ok(());
        };
        for (&player, peer) in &self.peers {
            if peer.out.is_none()
                || peer.dead
                || peer.zones.is_some_and(|(_, town_npcs)| town_npcs >= 3)
                || self.spawn_random.next_below(600) != 0
            {
                continue;
            }
            let center = peer.center_for_npcs(world);
            if (0..2).any(|axis| {
                !(0. ..f32::from(world.data.size[axis]) * TILE_SIZE).contains(&center[axis])
            }) {
                continue;
            }
            if self
                .enemies
                .values()
                .filter(|e| spawning::nearby(center, e.sync.position))
                .count()
                >= spawning::NEARBY_LIMIT
            {
                continue;
            }
            let viewers: Vec<_> = self
                .peers
                .values()
                .filter(|p| p.out.is_some())
                .map(|p| p.center_for_npcs(world))
                .collect();
            let Some([x, y]) =
                spawning::pick_ground(world, center, &viewers, &mut self.spawn_random)
            else {
                continue;
            };
            if !peer.sections.contains(&LoadedWorld::section_at([x, y])) {
                continue;
            }
            let kind =
                if self.spawn_random.next_below(3) == 0 || x.abs_diff(world.data.spawn[0]) < 200 {
                    -3
                } else {
                    1
                };
            let Some(stats) = Enemy::stats(i32::from(kind)) else {
                continue;
            };
            let origin = Origin::Natural {
                time_left: spawning::DESPAWN_TICKS,
                hops: hopping::Hops::default(),
            };
            let [width, height] = stats.size;
            let [x, y] = [x, y].map(|n| f32::from(n) * TILE_SIZE);
            let mut enemy = Enemy::new(
                slot,
                kind,
                [x + 8. - (width / 2.).floor(), y - height],
                stats,
                origin,
            );
            let generation = &mut self.npc_generations[usize::from(slot)];
            *generation = generation.wrapping_add(1);
            enemy.sync.generation = *generation;
            enemy.sync.target = u16::from(player);
            enemy.sync.right = center[0] > x;
            let spawn = Packet::NpcSync(NpcSync {
                spawning: true,
                ..enemy.snapshot()
            })
            .encode()?;
            self.enemies.insert(slot, enemy);
            self.send(None, spawn);
            return Ok(());
        }
        Ok(())
    }

    pub(super) fn advance_enemies(&mut self, world: &LoadedWorld) -> Result<(), Error> {
        if self.enemies.is_empty() {
            return Ok(());
        }
        let mut batch = BytesMut::new();
        let mut positions = Vec::new();
        let mut expired = Vec::new();
        let players: Vec<_> = self
            .peers
            .iter()
            .filter(|(_, peer)| peer.out.is_some() && !peer.dead)
            .map(|(&slot, peer)| (slot, peer.center_for_npcs(world)))
            .collect();
        let daytime = world.is_daytime();
        world.with_tile_cache(|revision, tile_at| {
            for enemy in self.enemies.values_mut() {
                let before = enemy.sync.position;
                if let Origin::Natural { time_left, .. } = &mut enemy.origin {
                    if players
                        .iter()
                        .copied()
                        .any(|(_, center)| spawning::nearby(center, before))
                    {
                        *time_left = spawning::DESPAWN_TICKS;
                    } else {
                        *time_left = time_left.saturating_sub(1);
                    }
                    if *time_left == 0 {
                        enemy.life = 0;
                        expired.push(enemy.sync.slot);
                        batch.extend_from_slice(&Packet::NpcSync(enemy.snapshot()).encode()?);
                        continue;
                    }
                }
                if enemy.advance(revision, world, daytime, &players, tile_at) {
                    batch.extend_from_slice(&Packet::NpcSync(enemy.snapshot()).encode()?);
                }
                if enemy.sync.position != before && matches!(enemy.origin, Origin::Saved) {
                    positions.push((enemy.sync.slot, enemy.sync.position));
                }
            }
            Ok::<_, Error>(())
        })?;
        for slot in expired {
            self.enemies.remove(&slot);
        }
        world.update_saved_npc_positions(&positions);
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
            let saved_slot = matches!(enemy.origin, Origin::Saved).then_some(strike.slot);
            let loot = enemy.loot(&mut self.loot_random);
            let name = enemy.stats.name;
            self.enemies.remove(&strike.slot);
            self.record_enemy_kill(player, state.kind, saved_slot, name)?;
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

    pub(super) fn enemy_name(&self, slot: i16) -> Option<&'static str> {
        self.enemies
            .get(&u8::try_from(slot).ok()?)
            .map(|enemy| enemy.stats.name)
    }

    pub(super) fn enemy_snapshot(
        &self,
        early: &[NpcSync],
        bytes: &mut BytesMut,
    ) -> Result<(), Error> {
        for &npc in early.iter().filter(|n| {
            self.enemies
                .get(&n.slot)
                .is_none_or(|enemy| enemy.sync.generation != n.generation)
        }) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::players::{Event, WorldEntry};
    use std::{collections::BTreeSet, sync::Arc};
    use terraria_protocol::{Frame, Movement};
    use terraria_world::{Tile, World};
    use tokio::sync::mpsc;

    #[test]
    fn a_surface_slime_uses_two_small_hops_then_a_higher_hop_and_retargets_after_damage() {
        let fixture =
            World::parse(include_bytes!("../../../../docs/fixtures/entry-326.wld").to_vec())
                .unwrap();
        let world = LoadedWorld::new(fixture).unwrap();
        let stats = Enemy::stats(1).unwrap();
        let origin = Origin::Natural {
            time_left: spawning::DESPAWN_TICKS,
            hops: hopping::Hops::default(),
        };
        let floor_y = 234. * TILE_SIZE - stats.size[1];
        let mut enemy = Enemy::new(4, 1, [3008., floor_y], stats, origin);
        enemy.sync.target = 0;
        enemy.sync.right = true;
        let mut sample_floor = |[_, y]: [i16; 2]| {
            Some(Tile {
                block: (y == 234).then_some(2),
                ..Default::default()
            })
        };
        let mut launches = Vec::new();
        for tick in 1..=450 {
            let before = enemy.sync.velocity[1];
            let synced = enemy.advance(0, &world, true, &[], &mut sample_floor);
            if before == 0. && enemy.sync.velocity[1] < 0. {
                assert!(synced);
                launches.push((tick, enemy.sync.velocity[1]));
            }
        }
        assert_eq!(launches.len(), 3);
        assert_eq!(launches[0].0, 100);
        assert_eq!(launches[0].1, launches[1].1);
        assert!(launches[2].1 < launches[1].1 - 1.5);

        enemy.apply_hit(NpcStrike {
            slot: 4,
            generation: 0,
            damage: 2,
            knockback: 0.,
            direction: -1,
            critical: false,
        });
        let x = enemy.sync.position[0];
        let players = [(0, [x + 320., floor_y]), (1, [x - 128., floor_y])];
        let retargeted = (0..180).any(|_| {
            enemy.advance(0, &world, true, &players, &mut sample_floor);
            enemy.sync.velocity[1] < 0. && enemy.sync.velocity[0] < -1. && enemy.sync.target == 1
        });
        assert!(retargeted);
    }

    fn next_spawn(roster: &mut Roster, world: &LoadedWorld) -> Result<NpcSync, Error> {
        for _ in 0..10_000 {
            roster.spawn_surface_enemy(world)?;
            if let Some(enemy) = roster.enemies.values().next() {
                return Ok(enemy.snapshot());
            }
        }
        Err(Error::Invalid("surface fixture failed to spawn an enemy"))
    }

    #[test]
    fn natural_enemies_reuse_slots_safely_and_expire_without_a_world_edit() {
        let world =
            World::parse(include_bytes!("../../../../docs/fixtures/entry-326.wld").to_vec())
                .unwrap();
        let floor = Tile {
            block: Some(2),
            ..Tile::default()
        };
        let ground = (1788..=1972).map(|x| ([x, 234], floor)).collect();
        let world = world.with_edits(&ground, &BTreeMap::new()).unwrap();
        let world = Arc::new(LoadedWorld::new(world).unwrap());
        let mut roster = Roster::new(Some(world.clone()), Default::default());
        let (out, _receiver) = mpsc::channel(32);
        roster
            .handle(Event::Join {
                slot: 0,
                character: Box::default(),
                entry: WorldEntry {
                    sections: BTreeSet::from([[8, 1], [9, 1]]),
                    ..Default::default()
                },
                out,
            })
            .unwrap();
        let movement = Movement {
            player: 0,
            flags: [0; 4],
            selected: 0,
            position: [1880. * 16. - 2., 234. * 16. - 42.],
            velocity: None,
            mount: None,
            return_points: None,
            camera: None,
        };
        roster.peers.get_mut(&0).unwrap().movement = Some(movement);

        let first = next_spawn(&mut roster, &world).unwrap();
        let hit = NpcStrike {
            slot: first.slot,
            generation: first.generation,
            damage: 45,
            knockback: 0.,
            direction: 1,
            critical: false,
        };
        roster.strike_npc(0, hit).unwrap();
        assert!(roster.enemies.is_empty());
        let revision_after_kill = world.revision();
        let second = next_spawn(&mut roster, &world).unwrap();
        assert_eq!(first.slot, second.slot);
        assert_eq!(first.generation.wrapping_add(1), second.generation);
        roster.strike_npc(0, hit).unwrap();
        assert_eq!(roster.entry_enemies(), [second]);

        let mut catch_up = BytesMut::new();
        roster.enemy_snapshot(&[first], &mut catch_up).unwrap();
        let read =
            |bytes: &mut BytesMut| Packet::decode(&Frame::split(bytes).unwrap().unwrap()).unwrap();
        assert_eq!(
            read(&mut catch_up),
            Packet::NpcSync(NpcSync {
                life: NpcLife::Byte(0),
                ..first
            })
        );
        assert_eq!(read(&mut catch_up), Packet::NpcSync(second));
        assert!(catch_up.is_empty());

        roster.peers.get_mut(&0).unwrap().movement = Some(Movement {
            position: [16_000., 2000.],
            ..movement
        });
        for _ in 1..spawning::DESPAWN_TICKS {
            roster.advance_enemies(&world).unwrap();
        }
        assert!(!roster.enemies.is_empty());
        roster.advance_enemies(&world).unwrap();
        assert!(roster.enemies.is_empty());
        assert_eq!(world.revision(), revision_after_kill);
    }
}
