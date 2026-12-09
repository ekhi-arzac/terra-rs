mod angler;
mod banners;
mod bestiary;
mod housing;
mod liquid_flow;
pub(crate) mod pumps;
pub(super) mod signs;
pub(super) mod wiring;

use crate::containers::{ContainerLayout, StackChanges};
use crate::{Error, write_packet};
use bytes::{Bytes, BytesMut};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{Arc, RwLock},
};
use terraria_protocol::Error as ProtocolError;
use terraria_protocol::{
    BannerState, LiquidUpdate, NetworkText, Packet, WorldData,
    section::{SECTION_HEIGHT, SECTION_WIDTH},
};
use terraria_protocol::{TilePatch, section::section_tile};
use terraria_world::{AnglerState, BestiaryState, ChestStack, SavedWorldChanges, Tile, World};
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    sync::Semaphore,
};

pub(super) const BANNER_INTERVAL: i32 = 50;

pub(super) struct LoadedWorld {
    pub data: WorldData,
    time_rate: u32,
    rain_frozen: bool,
    pub residents: Vec<crate::residents::Resident>,
    resident_state: Bytes,
    join_state: bytes::Bytes,
    source: World,
    workers: Arc<Semaphore>,
    edits: RwLock<WorldEdits>,
}

pub(super) struct SectionSnapshot {
    index: [u16; 2],
    tiles: Vec<([i16; 2], Tile)>,
    chests: Bytes,
    chest_objects: Vec<terraria_protocol::section::SectionObject>,
    sign_objects: Vec<terraria_protocol::section::SectionObject>,
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct TileBounds {
    start: [i16; 2],
    end: [i16; 2],
}
impl TileBounds {
    fn new(pos: [i16; 2]) -> Self {
        Self {
            start: pos,
            end: pos,
        }
    }

    fn include(&mut self, pos: [i16; 2]) {
        for axis in 0..2 {
            self.start[axis] = self.start[axis].min(pos[axis]);
            self.end[axis] = self.end[axis].max(pos[axis]);
        }
    }

    fn contains(self, point: [i16; 2]) -> bool {
        (0..2).all(|axis| (self.start[axis]..=self.end[axis]).contains(&point[axis]))
    }
}
struct TileEdit {
    revision: u64,
    tile: Tile,
    footprint: Option<TileBounds>,
}

struct SavedNpcEdit {
    revision: u64,
    position: Option<[f32; 2]>,
}

#[derive(Default)]
struct WorldEdits {
    clock: terraria_world::WorldClock,
    rain: terraria_world::RainState,
    angler: AnglerState,
    angler_revision: u64,
    banners: BannerState,
    banner_revision: u64,
    bestiary: BestiaryState,
    bestiary_revision: u64,
    housing: housing::Housing,
    forest_saplings: BTreeSet<[i16; 2]>,
    liquids: liquid_flow::LiquidQueue,
    clock_revision: u64,
    content_revision: u64,
    tiles: BTreeMap<[u16; 2], BTreeMap<[i16; 2], TileEdit>>,
    revision: u64,
    containers: crate::containers::Containers,
    signs: signs::Signs,
    saved_npc_edits: BTreeMap<u8, SavedNpcEdit>,
}

impl WorldEdits {
    fn apply_clock(&self, info: &mut WorldData) {
        self.clock.apply(info);
        info.rain = self.rain.intensity();
    }
}

/// Owned by the single disk writer. Readers continue using the original world and live edits.
#[derive(Default)]
pub(super) struct Checkpoint {
    pub(super) revision: u64,
    published: Option<World>,
}

impl LoadedWorld {
    pub fn save_changes(
        &self,
        path: &std::path::Path,
        checkpoint: &mut Checkpoint,
    ) -> Result<bool, Error> {
        let edits = self.edits.read().unwrap();
        let revision = edits.revision;
        if revision == checkpoint.revision {
            return Ok(false);
        }
        let (blocks, containers, signs) = if edits.content_revision > checkpoint.revision {
            let blocks = edits
                .tiles
                .values()
                .flat_map(|s| s.iter())
                .filter(|(_, edit)| edit.revision > checkpoint.revision)
                .map(|(&pos, edit)| (pos, edit.tile))
                .collect();
            (
                blocks,
                edits.containers.changes(checkpoint.revision),
                edits.signs.changes(checkpoint.revision),
            )
        } else {
            Default::default()
        };
        let clock = edits.clock;
        let rain = edits.rain;
        let angler = (edits.angler_revision > checkpoint.revision).then(|| edits.angler.clone());
        let banners = (edits.banner_revision > checkpoint.revision).then(|| edits.banners.clone());
        let bestiary =
            (edits.bestiary_revision > checkpoint.revision).then(|| edits.bestiary.clone());
        let town_homes = edits.housing.edits(checkpoint.revision);
        let npcs = edits
            .saved_npc_edits
            .values()
            .any(|edit| edit.revision > checkpoint.revision)
            .then(|| {
                self.source
                    .npcs()
                    .iter()
                    .enumerate()
                    .filter(|(_, npc)| npc.town.is_none())
                    .filter_map(|(index, npc)| {
                        let position = match edits.saved_npc_edits.get(&(index as u8)) {
                            Some(edit) => edit.position?,
                            None => npc.position,
                        };
                        Some(terraria_world::Npc {
                            position,
                            ..npc.clone()
                        })
                    })
                    .collect::<Vec<_>>()
            });
        drop(edits);
        let base = checkpoint.published.as_ref().unwrap_or(&self.source);
        let updated = base.checkpoint_with_world_changes(
            &blocks,
            &containers,
            &signs,
            SavedWorldChanges {
                clock: Some(clock),
                rain: Some(rain),
                angler: angler.as_ref(),
                non_town_npcs: npcs.as_deref(),
                banners: banners.as_ref(),
                bestiary: bestiary.as_ref(),
                town_homes: town_homes.as_ref(),
            },
        )?;
        base.publish_edits(&updated, path)?;
        checkpoint.published = Some(updated);
        checkpoint.revision = revision;
        tracing::info!(world=%path.display(), tiles=blocks.len(), chests=containers.len(), signs=signs.len(), "saved world changes");
        Ok(true)
    }

    pub fn new(source: World) -> Result<Self, Error> {
        let state = source.join_state()?;
        let data = state.info;
        let (time_rate, rain_frozen) = source.saved_time_settings()?;
        let clock = terraria_world::WorldClock::from_world(source.metadata().time, &data);
        let mut join_state = bytes::BytesMut::new();
        let residents = crate::residents::Resident::load(&source)?;
        let housing = housing::Housing::load(&source, &residents);
        for resident in &residents {
            join_state.extend_from_slice(&Packet::NpcSync(resident.sync).encode()?);
            join_state.extend_from_slice(
                &Packet::NpcBuffs {
                    slot: i16::from(resident.sync.slot),
                    buffs: Vec::new(),
                }
                .encode()?,
            );
        }
        let resident_state = join_state.split().freeze();
        for p in [
            Packet::TowerShields(state.shields),
            Packet::CavernMonsters(state.cavern_monsters),
        ] {
            join_state.extend_from_slice(&p.encode()?);
        }
        let workers = Arc::new(Semaphore::new(
            std::thread::available_parallelism()
                .map_or(1, usize::from)
                .min(4),
        ));
        let containers = crate::containers::Containers::load(&source);
        let signs = signs::Signs::load(&source);
        Ok(Self {
            data,
            time_rate,
            rain_frozen,
            residents,
            resident_state,
            join_state: join_state.freeze(),
            edits: RwLock::new(WorldEdits {
                containers,
                signs,
                clock,
                rain: state.rain,
                angler: state.angler,
                banners: state.banners,
                bestiary: source.bestiary().clone(),
                housing,
                forest_saplings: source.forest_saplings().iter().copied().collect(),
                ..Default::default()
            }),
            source,
            workers,
        })
    }
    pub fn current_time(&self, info: &mut WorldData) -> u64 {
        let edits = self.edits.read().unwrap();
        edits.apply_clock(info);
        edits.revision
    }
    pub fn saved_npcs(&self) -> &[terraria_world::Npc] {
        self.source.npcs()
    }

    pub fn surface(&self) -> f64 {
        self.source.metadata().surface
    }

    pub fn is_daytime(&self) -> bool {
        self.edits.read().unwrap().clock.daytime
    }

    pub fn can_spawn_surface_slimes(&self) -> bool {
        // These rules apply to ordinary pre-Hardmode days. Special seeds and
        // active events select their own spawn rules in the reference.
        let flags = self.data.progression;
        if self.data.game_mode != 0
            || self.data.invasion != 0
            || flags[0] & 16 != 0
            || flags[2] & 4 != 0
            || flags[6] & 0x90 != 0
            || flags[7] & 0x1b != 0
            || flags[9] & 0xda != 0
        {
            return false;
        }
        let edits = self.edits.read().unwrap();
        let clock = edits.clock;
        edits.rain.intensity() <= 0. && clock.daytime && !clock.eclipse && !clock.blood_moon
    }

    pub fn update_saved_npc_positions(&self, changes: &[(u8, [f32; 2])]) {
        if changes.is_empty() {
            return;
        }
        let mut edits = self.edits.write().unwrap();
        edits.revision += 1;
        let revision = edits.revision;
        for &(slot, position) in changes {
            edits.saved_npc_edits.insert(
                slot,
                SavedNpcEdit {
                    revision,
                    position: Some(position),
                },
            );
        }
    }
    pub fn angler_quest(&self, name: &str) -> Packet {
        let edits = self.edits.read().unwrap();
        Packet::AnglerQuest {
            quest: edits.angler.quest as u8,
            completed: edits.angler.completed.iter().any(|player| player == name),
        }
    }
    pub fn finish_angler_quest(&self, name: &str) {
        let mut edits = self.edits.write().unwrap();
        if edits.angler.completed.iter().any(|player| player == name) {
            return;
        }
        edits.angler.completed.push(name.to_owned());
        edits.revision += 1;
        edits.angler_revision = edits.revision;
    }
    pub fn advance_time(
        &self,
        quest_random: &mut terraria_world::WorldRandom,
    ) -> (Option<Packet>, Option<(Packet, bool)>) {
        let mut edits = self.edits.write().unwrap();
        let previous_clock = edits.clock;
        let previous_rain = edits.rain;
        let rate = edits.clock.effective_rate(self.time_rate);
        let lanterns = self.data.progression[5] & 2 != 0;
        let has_surface = self.surface() > 50. || self.data.progression[7] & 16 != 0;
        let rain_stopped = !self.rain_frozen && has_surface && edits.rain.tick(rate, lanterns);
        let transition = edits.clock.tick(self.time_rate);
        if edits.clock == previous_clock && edits.rain == previous_rain {
            return (None, None);
        }
        edits.revision += 1;
        let rain = rain_stopped.then(|| {
            edits.clock_revision = edits.revision;
            let mut data = self.data.clone();
            previous_clock.apply(&mut data);
            data.rain = edits.rain.intensity();
            Packet::WorldData(Box::new(data))
        });
        let phase = transition.then(|| {
            let dawn = edits.clock.daytime;
            if dawn {
                edits.angler.quest = i32::from(angler::pick_quest(
                    &self.data,
                    self.surface() > 50.,
                    quest_random,
                ));
                edits.angler.completed.clear();
                edits.angler_revision = edits.revision;
            }
            (self.clock_update(&mut edits), dawn)
        });
        (rain, phase)
    }
    pub fn activate_dial(&self, dusk: bool) -> Option<Packet> {
        let mut edits = self.edits.write().unwrap();
        if !edits.clock.activate_dial(dusk) {
            return None;
        }
        edits.revision += 1;
        Some(self.clock_update(&mut edits))
    }
    fn clock_update(&self, edits: &mut WorldEdits) -> Packet {
        edits.clock_revision = edits.revision;
        let mut data = self.data.clone();
        edits.apply_clock(&mut data);
        Packet::WorldData(Box::new(data))
    }
    pub fn section_at([x, y]: [i16; 2]) -> [u16; 2] {
        [x as u16 / SECTION_WIDTH, y as u16 / SECTION_HEIGHT]
    }
    pub fn tile(&self, pos: [i16; 2]) -> Option<Tile> {
        self.tile_at(pos, &self.edits.read().unwrap())
    }

    pub(super) fn with_tile_cache<R>(
        &self,
        use_tiles: impl FnOnce(u64, &mut dyn FnMut([i16; 2]) -> Option<Tile>) -> R,
    ) -> R {
        let edits = self.edits.read().unwrap();
        let mut cache = std::collections::HashMap::new();
        use_tiles(edits.content_revision, &mut |pos| {
            *cache
                .entry(pos)
                .or_insert_with(|| self.tile_at(pos, &edits))
        })
    }

    fn tile_at(&self, pos: [i16; 2], edits: &WorldEdits) -> Option<Tile> {
        if let Some(edit) = edits
            .tiles
            .get(&Self::section_at(pos))
            .and_then(|s| s.get(&pos))
        {
            return Some(edit.tile);
        }
        self.source
            .tile(u32::try_from(pos[0]).ok()?, u32::try_from(pos[1]).ok()?)
            .ok()
    }

    pub fn with_block(mut tile: Tile, block: Option<u16>) -> Tile {
        tile.block = block;
        tile.frame = None;
        tile.block_paint = 0;
        tile.flags[1] &= !0x70; // slope and half-brick
        tile.flags[2] &= !4; // inactive block
        tile.flags[3] &= !0x0a; // block invisibility and fullbright
        tile
    }
    pub fn commit_tiles(&self, changes: &[([i16; 2], Tile)], bounds: Option<TileBounds>) {
        let mut edits = self.edits.write().unwrap();
        self.record_tiles(&mut edits, changes, bounds);
    }
    pub fn update_liquid(&self, update: LiquidUpdate) -> Option<Packet> {
        let mut edits = self.edits.write().unwrap();
        let mut tile = self.tile_at(update.position, &edits)?;
        let liquid = (update.amount != 0).then_some((update.kind, update.amount));
        if tile.liquid != liquid {
            tile.liquid = liquid;
            self.record_tiles(&mut edits, &[(update.position, tile)], None);
        } else if liquid.is_some() {
            return None;
        }
        Some(if update.amount == 0 {
            Packet::LiquidUpdate(update)
        } else {
            Packet::LiquidBatch(vec![update])
        })
    }
    pub fn commit_chest(
        &self,
        origin: [i16; 2],
        action: u8,
        changes: &[([i16; 2], Tile)],
        bounds: TileBounds,
    ) -> Option<i16> {
        let mut edits = self.edits.write().unwrap();
        let rev = edits.revision + 1;
        let id = if action.is_multiple_of(2) {
            edits.containers.create(origin, rev)
        } else {
            edits.containers.remove_empty(origin, rev, action)
        }?;
        self.record_tiles(&mut edits, changes, Some(bounds));
        Some(id)
    }
    fn record_tiles(
        &self,
        edits: &mut WorldEdits,
        changes: &[([i16; 2], Tile)],
        bounds: Option<TileBounds>,
    ) {
        edits.revision += 1;
        let revision = edits.revision;
        edits.content_revision = revision;
        for &(pos, tile) in changes {
            edits.liquids.wake(pos, self.data.size);
            if crate::trees::sapling_base(pos, tile) == Some(pos) {
                edits.forest_saplings.insert(pos);
            } else {
                edits.forest_saplings.remove(&pos);
            }
            let section = edits.tiles.entry(Self::section_at(pos)).or_default();
            // Wall changes can preserve a recently placed station's block and frame.
            let footprint = bounds.or_else(|| {
                let old = section.get(&pos)?;
                if old.tile.block == tile.block && old.tile.frame == tile.frame {
                    old.footprint
                } else {
                    None
                }
            });
            section.insert(
                pos,
                TileEdit {
                    revision,
                    tile,
                    footprint,
                },
            );
        }
        self.revalidate_housing(edits, changes);
    }

    pub(super) fn sample_forest_growth(
        &self,
        random: &mut terraria_world::WorldRandom,
    ) -> Vec<[i16; 2]> {
        let edits = self.edits.read().unwrap();
        if edits.forest_saplings.is_empty() || self.data.progression[7] & 0x18 != 0 {
            return Vec::new();
        }
        let [width, height] = self.data.size;
        let surface = (self.surface() as i16).saturating_sub(1);
        if width <= 20 || surface <= 10 {
            return Vec::new();
        }
        let density = if edits.rain.intensity() > 0. {
            0.000045
        } else {
            0.00003
        };
        let attempts = (f64::from(width) * f64::from(height) * density).ceil() as usize;
        let mut growth = Vec::new();
        for _ in 0..attempts {
            let x = 10 + random.next_below((width - 20) as u16) as i16;
            let y = 10 + random.next_below((surface - 10) as u16) as i16;
            if let Some(base) = [[x, y], [x, y + 1]]
                .into_iter()
                .find(|pos| edits.forest_saplings.contains(pos))
                && random.next_below(20) == 0
            {
                growth.push(base);
            }
        }
        growth
    }

    pub(super) fn fertilizer_targets(&self, position: [f32; 2], targets: &mut BTreeSet<[i16; 2]>) {
        const SIZE: f32 = 64.;
        let [left, top] = position.map(|px| (px / 16.).floor() as i16);
        let [right, bottom] = position.map(|px| ((px + SIZE) / 16.).ceil() as i16);
        targets.extend(
            self.edits
                .read()
                .unwrap()
                .forest_saplings
                .range([left, i16::MIN]..[right, i16::MIN])
                .copied()
                .filter(|&[_, y]| (top..=bottom).contains(&y)),
        );
    }

    pub fn tile_patch(pos: [i16; 2], tile: Tile) -> Result<Bytes, ProtocolError> {
        Packet::TilePatch(Box::new(TilePatch {
            origin: pos,
            size: [1, 1],
            reason: 0,
            tiles: vec![section_tile(tile)],
        }))
        .encode()
    }

    /// Fill the small rectangle around each part of the edit using the proposed tiles.
    pub fn patches(
        &self,
        changes: &[([i16; 2], Tile)],
    ) -> Result<Vec<([u16; 2], Bytes)>, ProtocolError> {
        let changed: BTreeMap<_, _> = changes.iter().copied().collect();
        let mut rectangles = BTreeMap::new();
        for &pos in changed.keys() {
            rectangles
                .entry(Self::section_at(pos))
                .or_insert_with(|| TileBounds::new(pos))
                .include(pos);
        }
        let edits = self.edits.read().unwrap();
        rectangles
            .into_iter()
            .map(|(section, bounds)| {
                Ok((section, self.encode_rectangle(bounds, &edits, &changed)?))
            })
            .collect()
    }

    /// Multi-tile objects need one patch even when their footprint straddles two sections.
    pub fn footprint_patch(
        &self,
        changes: &[([i16; 2], Tile)],
    ) -> Result<(TileBounds, Bytes), ProtocolError> {
        let changed: BTreeMap<_, _> = changes.iter().copied().collect();
        let mut bounds = TileBounds::new(
            *changed
                .first_key_value()
                .ok_or(ProtocolError::Invalid("empty footprint"))?
                .0,
        );
        for &pos in changed.keys() {
            bounds.include(pos);
        }
        Ok((
            bounds,
            self.encode_rectangle(bounds, &self.edits.read().unwrap(), &changed)?,
        ))
    }

    fn encode_rectangle(
        &self,
        bounds: TileBounds,
        edits: &WorldEdits,
        changed: &BTreeMap<[i16; 2], Tile>,
    ) -> Result<Bytes, ProtocolError> {
        let [x, y] = bounds.start;
        let [right, bottom] = bounds.end;
        let size = [
            i32::from(right) - i32::from(x) + 1,
            i32::from(bottom) - i32::from(y) + 1,
        ]
        .map(u8::try_from);
        let [Ok(width), Ok(height)] = size else {
            return Err(ProtocolError::Invalid("terrain patch dimensions"));
        };
        let mut tiles = Vec::with_capacity(usize::from(width) * usize::from(height));
        for column in x..=right {
            for row in y..=bottom {
                let pos = [column, row];
                let tile = changed
                    .get(&pos)
                    .copied()
                    .or_else(|| self.tile_at(pos, edits))
                    .ok_or(ProtocolError::Invalid("terrain patch coordinate"))?;
                tiles.push(section_tile(tile));
            }
        }
        Packet::TilePatch(Box::new(TilePatch {
            origin: bounds.start,
            size: [width, height],
            reason: 0,
            tiles,
        }))
        .encode()
    }

    pub fn chest_section(&self, chest: i16) -> Option<[u16; 2]> {
        self.edits
            .read()
            .unwrap()
            .containers
            .position(chest)
            .map(Self::section_at)
    }
    pub fn chest_at(&self, pos: [i16; 2]) -> Option<i16> {
        self.edits.read().unwrap().containers.at(pos)
    }
    pub fn chest_name(&self, id: i16) -> Option<Packet> {
        self.edits.read().unwrap().containers.name(id)
    }
    pub fn rename_chest(&self, id: i16, name: String) -> Option<Packet> {
        let mut edits = self.edits.write().unwrap();
        let rev = edits.revision + 1;
        let packet = edits.containers.rename(id, name, rev)?;
        edits.revision = rev;
        edits.content_revision = rev;
        Some(packet)
    }
    pub fn revision(&self) -> u64 {
        self.edits.read().unwrap().revision
    }
    pub fn catch_up(
        &self,
        since: u64,
        sent: &std::collections::BTreeSet<[u16; 2]>,
        out: &mut BytesMut,
    ) -> Result<(), ProtocolError> {
        let edits = self.edits.read().unwrap();
        if edits.clock_revision > since {
            let mut data = self.data.clone();
            edits.apply_clock(&mut data);
            out.extend_from_slice(&Packet::WorldData(Box::new(data)).encode()?);
        }
        if edits.banner_revision > since {
            out.extend_from_slice(&Packet::BannerState(Box::new(edits.banners.clone())).encode()?);
        }
        if edits.bestiary_revision > since {
            bestiary::append_snapshot(&edits.bestiary, out)?;
        }
        if edits.content_revision <= since {
            return Ok(());
        }
        edits.containers.removed_since(since, sent, out)?;
        edits.signs.removed_since(since, sent, out)?;
        let mut footprints = BTreeSet::new();
        for index in sent {
            if let Some(changes) = edits.tiles.get(index) {
                for (&pos, edit) in changes {
                    if edit.revision > since {
                        if let Some(bounds) = edit.footprint {
                            footprints.insert(bounds);
                        } else {
                            out.extend_from_slice(&Self::tile_patch(pos, edit.tile)?);
                        }
                    }
                }
            }
        }
        for bounds in footprints {
            out.extend_from_slice(&self.encode_rectangle(bounds, &edits, &BTreeMap::new())?);
        }
        edits.signs.catch_up(since, sent, out)?;
        edits.containers.catch_up(since, sent, out)
    }
    pub fn edit_chest(&self, id: i16, slot: u8, value: ChestStack) -> bool {
        let mut edits = self.edits.write().unwrap();
        let rev = edits.revision + 1;
        if !edits.containers.edit_slot(id, slot, value, rev) {
            return false;
        }
        edits.revision = rev;
        edits.content_revision = rev;
        true
    }
    pub fn quick_stack(
        &self,
        position: [f32; 2],
        sections: &BTreeSet<[u16; 2]>,
        occupied: &BTreeSet<i16>,
        items: &mut [terraria_protocol::Equipment],
    ) -> StackChanges {
        let mut edits = self.edits.write().unwrap();
        let candidates = edits.containers.nearby(position, sections);
        let destinations = candidates
            .into_iter()
            .filter_map(|(id, pos)| {
                let tile = self.tile_at(pos, &edits)?;
                let container = ContainerLayout::from_tile(pos, tile)?;
                (container.origin == pos)
                    .then_some((id, occupied.contains(&id) || container.locked()))
            })
            .collect::<Vec<_>>();
        let revision = edits.revision + 1;
        let changes = edits.containers.quick_stack(&destinations, items, revision);
        if !changes.chests.is_empty() {
            edits.revision = revision;
            edits.content_revision = revision;
        }
        changes
    }
    pub fn chest_contents(&self, id: i16) -> Result<BytesMut, ProtocolError> {
        let mut batch = BytesMut::new();
        self.edits
            .read()
            .unwrap()
            .containers
            .write_contents(id, &mut batch)?;
        Ok(batch)
    }
    pub fn craft_from_chests(
        &self,
        position: [f32; 2],
        sections: &BTreeSet<[u16; 2]>,
        occupied: &BTreeSet<i16>,
        request: &terraria_protocol::ChestCraft,
    ) -> Option<BTreeMap<(i16, u8), ChestStack>> {
        let mut edits = self.edits.write().unwrap();
        let mut candidates: BTreeMap<_, _> = edits
            .containers
            .nearby(position, sections)
            .into_iter()
            .collect();
        let sources: Vec<_> = request
            .chests
            .iter()
            .filter_map(|&id| {
                let id = i16::try_from(id).ok()?;
                let pos = candidates.remove(&id)?;
                let container = ContainerLayout::from_tile(pos, self.tile_at(pos, &edits)?)?;
                (container.origin == pos && !container.locked() && !occupied.contains(&id))
                    .then_some(id)
            })
            .collect();
        let revision = edits.revision + 1;
        let changes = edits
            .containers
            .craft(&sources, &request.ingredients, revision)?;
        if !changes.is_empty() {
            edits.revision = revision;
            edits.content_revision = revision;
        }
        Some(changes)
    }
    pub fn contains(&self, index: [u16; 2]) -> bool {
        u32::from(index[0]) * u32::from(SECTION_WIDTH) < self.source.metadata().width
            && u32::from(index[1]) * u32::from(SECTION_HEIGHT) < self.source.metadata().height
    }
    pub fn section_snapshot(&self, index: [u16; 2]) -> Result<SectionSnapshot, ProtocolError> {
        let edits = self.edits.read().unwrap();
        let tiles = edits
            .tiles
            .get(&index)
            .into_iter()
            .flatten()
            .map(|(&pos, edit)| (pos, edit.tile))
            .collect();
        let mut chests = BytesMut::new();
        let chest_objects = edits.containers.section_snapshot(index, &mut chests)?;
        Ok(SectionSnapshot {
            index,
            tiles,
            chests: chests.freeze(),
            chest_objects,
            sign_objects: edits.signs.snapshot(index),
        })
    }

    pub async fn send_section<W: AsyncWrite + Unpin>(
        self: &Arc<Self>,
        out: &mut W,
        snapshot: SectionSnapshot,
    ) -> Result<(), Error> {
        let permit = Arc::clone(&self.workers)
            .acquire_owned()
            .await
            .map_err(io::Error::other)?;
        let source = Arc::clone(self);
        let SectionSnapshot {
            index,
            tiles,
            chests,
            chest_objects,
            sign_objects,
        } = snapshot;
        let frame = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut section = source.source.section_with_edits(index, &tiles)?;
            section.chests = chest_objects;
            section.signs = sign_objects;
            Ok::<_, Error>(Packet::TileSection(Box::new(section)).encode()?)
        })
        .await??;
        out.write_all(&frame).await?;
        out.write_all(&chests).await?;
        for resident in &self.residents {
            let tile = resident.sync.position.map(|p| (p / 16.) as i16);
            if Self::section_at(tile) == index {
                write_packet(out, &Packet::NpcSync(resident.sync)).await?;
            }
        }
        Ok(())
    }
    pub async fn transfer<W: AsyncWrite + Unpin>(
        self: &Arc<Self>,
        out: &mut W,
        spawn: [i32; 2],
        team: u8,
    ) -> Result<std::collections::BTreeSet<[u16; 2]>, Error> {
        let sections = initial_sections(&self.data, spawn, team);
        write_packet(
            out,
            &Packet::Status {
                count: sections.len() as i32,
                text: NetworkText::key("LegacyInterface.44"),
                flags: 0,
            },
        )
        .await?;
        for &index in &sections {
            self.send_section(out, self.section_snapshot(index)?)
                .await?;
        }
        out.write_all(&self.resident_state).await?;
        let records = {
            let edits = self.edits.read().unwrap();
            let mut records = BytesMut::new();
            records
                .extend_from_slice(&Packet::BannerState(Box::new(edits.banners.clone())).encode()?);
            bestiary::append_snapshot(&edits.bestiary, &mut records)?;
            records.freeze()
        };
        out.write_all(&records).await?;
        out.write_all(&self.join_state).await?;
        Ok(sections.into_iter().collect())
    }
}

// Ordinary single-cell grass and background plants.
pub(super) fn is_solid_floor(tile: Tile) -> bool {
    // Common solid terrain, brick and platforms from the 1.4.6 tile tables.
    tile.flags[1] & 0x70 == 0
        && tile.flags[2] & 4 == 0
        && matches!(
            tile.block,
            Some(
                0..=2
                | 6..=9
                | 19
                | 23
                | 25
                | 30
                | 38..=41
                | 43..=47
                | 53
                | 56
                | 57
                | 59
                | 60
                | 70
                | 75
                | 76
                | 109
                | 112
                | 116..=119
                | 147
                | 161
                | 163
                | 164
                | 166..=169
                | 199
                | 229..=230
                | 421..=422
                | 633
                | 659
                | 661
                | 662,
            )
        )
}

pub(super) fn is_ground_cover(block: u16) -> bool {
    matches!(
        block,
        3 | 24 | 61 | 71 | 73 | 74 | 110 | 113 | 201 | 530 | 637
    )
}

fn initial_sections(data: &WorldData, personal: [i32; 2], team: u8) -> Vec<[u16; 2]> {
    let [width, height] = data.size.map(i32::from);
    let step_x = i32::from(SECTION_WIDTH);
    let step_y = i32::from(SECTION_HEIGHT);
    let mut sections = Vec::new();
    let mut add = |[x, y]: [i32; 2], additional: i32| {
        let x = x / step_x - 2;
        let y = y / step_y - 1;
        for sx in x.max(0)..(x + 5 + additional).min((width + step_x - 1) / step_x) {
            for sy in y.max(0)..(y + 3 + additional).min((height + step_y - 1) / step_y) {
                let index = [sx as u16, sy as u16];
                if !sections.contains(&index) {
                    sections.push(index);
                }
            }
        }
    };
    add(data.spawn.map(i32::from), 0);
    if (10..=width - 10).contains(&personal[0]) && (10..=height - 10).contains(&personal[1]) {
        add(personal, 1);
    }
    if team != 0
        && data.progression[9] & 32 != 0
        && let Some(point) = data.extra_spawns.get(usize::from(team))
    {
        add(point.map(i32::from), 1);
    }
    sections
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_surface_sample_can_grow_a_sapling_indexed_from_disk() -> Result<(), Error> {
        let source = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
        let width = source.metadata().width as u16;
        let surface = source.metadata().surface as u16 - 1;
        let (mut random, base) = (0..100)
            .find_map(|seed| {
                let mut sample = terraria_world::WorldRandom::new(seed);
                let x = 10 + sample.next_below(width - 20) as i16;
                let y = 10 + sample.next_below(surface - 10) as i16;
                // Select a deterministic sample of the upper tile of a valid sapling.
                (y > 30 && sample.next_below(20) == 0)
                    .then(|| (terraria_world::WorldRandom::new(seed), [x, y + 1]))
            })
            .unwrap();
        let [x, y] = base;
        let mut tiles = BTreeMap::new();
        for column in x - 2..=x + 2 {
            for row in y - 20..=y + 1 {
                let tile = match [column, row] {
                    [_, row] if row == y + 1 => Tile {
                        block: Some(2),
                        ..Default::default()
                    },
                    [column, row] if column == x && row >= y - 1 => Tile {
                        block: Some(crate::trees::SAPLING),
                        frame: Some((0, (row - y + 1) * 18)),
                        ..Default::default()
                    },
                    _ => Tile::default(),
                };
                tiles.insert([column, row], tile);
            }
        }
        let saved = source.with_edits(&tiles, &BTreeMap::new())?;
        assert!(saved.forest_saplings().contains(&base));
        let world = LoadedWorld::new(saved)?;
        assert!(world.sample_forest_growth(&mut random).contains(&base));
        let tree = crate::trees::mature(&world, base, &mut random).unwrap();
        world.commit_tiles(&tree, None);
        assert_eq!(world.tile(base).unwrap().block, Some(5));
        assert!(world.edits.read().unwrap().forest_saplings.is_empty());
        Ok(())
    }

    #[test]
    fn saved_npc_removal_uses_original_slots_across_checkpoints() -> Result<(), Error> {
        let source = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
        let first = source.npcs().len() as u8;
        let types = [1, 244, 243];
        let inserted = types.map(|kind| terraria_world::Npc {
            kind,
            position: [33_400., 3_670.],
            town: None,
        });
        let mut existing_bestiary = source.bestiary().clone();
        existing_bestiary.kills.insert("OtherEnemy".into(), 5);
        existing_bestiary.sights.insert("OtherCritter".into());
        existing_bestiary.chats.insert("OtherResident".into());
        let source = source.checkpoint_with_world_changes(
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            SavedWorldChanges {
                non_town_npcs: Some(&inserted),
                bestiary: Some(&existing_bestiary),
                ..Default::default()
            },
        )?;
        let initial_kills = source.join_state()?.banners.kills[69];
        let initial_bestiary = source
            .bestiary()
            .kills
            .get("BlueSlime")
            .copied()
            .unwrap_or_default();
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("residents.wld");
        source.save(&path)?;
        let world = LoadedWorld::new(source)?;
        let mut checkpoint = Checkpoint::default();
        let since = world.revision();
        world.record_enemy_kill(Some(first), Some(69), 1);
        assert_eq!(world.revision(), since + 1);
        world.finish_angler_quest("Tanner");
        let mut catch_up = BytesMut::new();
        world.catch_up(since, &BTreeSet::new(), &mut catch_up)?;
        let frame = terraria_protocol::Frame::split(&mut catch_up)?.unwrap();
        assert!(
            matches!(Packet::decode(&frame)?, Packet::BannerState(banners)
            if banners.kills[69] == initial_kills + 1)
        );
        let frame = terraria_protocol::Frame::split(&mut catch_up)?.unwrap();
        assert_eq!(
            Packet::decode(&frame)?,
            Packet::Bestiary(terraria_protocol::BestiaryUpdate::Kills {
                npc: 1,
                count: (initial_bestiary + 1) as u32,
            })
        );
        assert!(catch_up.is_empty());
        assert!(world.save_changes(&path, &mut checkpoint)?);
        world.record_enemy_kill(Some(first + 1), None, 0);
        assert!(world.save_changes(&path, &mut checkpoint)?);
        assert!(!world.save_changes(&path, &mut checkpoint)?);
        let saved = World::load(path)?;
        let state = saved.join_state()?;
        assert_eq!(state.banners.kills[69], initial_kills + 1);
        existing_bestiary
            .kills
            .insert("BlueSlime".into(), initial_bestiary + 1);
        assert_eq!(saved.bestiary(), &existing_bestiary);
        assert!(state.angler.completed.iter().any(|name| name == "Tanner"));
        assert_eq!(
            saved.npcs().iter().map(|npc| npc.kind).collect::<Vec<_>>(),
            [37, 22, 243]
        );
        assert_eq!(saved.npcs().last().unwrap().position, inserted[2].position);
        Ok(())
    }

    #[test]
    fn catch_up_keeps_a_station_in_one_patch_across_sections() {
        let source =
            World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec()).unwrap();
        let world = LoadedWorld::new(source).unwrap();
        let left = [2199, 233];
        let right = [2200, 233];
        let a = Tile {
            block: Some(18),
            frame: Some((0, 0)),
            ..Tile::default()
        };
        let b = Tile {
            frame: Some((18, 0)),
            ..a
        };
        let changes = [(left, a), (right, b)];
        let (footprint, _) = world.footprint_patch(&changes).unwrap();
        world.commit_tiles(&changes, Some(footprint));
        world.commit_tiles(&[(left, Tile { wall: 4, ..a })], None);
        let mut output = BytesMut::new();
        world
            .catch_up(
                0,
                &BTreeSet::from([LoadedWorld::section_at(left)]),
                &mut output,
            )
            .unwrap();
        let frame = terraria_protocol::Frame::split(&mut output)
            .unwrap()
            .unwrap();
        let Packet::TilePatch(patch) = Packet::decode(&frame).unwrap() else {
            panic!("expected station patch")
        };
        assert_eq!((patch.origin, patch.size), (left, [2, 1]));
        assert_eq!(patch.tiles, vec![Tile { wall: 4, ..a }, b]);
        assert!(output.is_empty());
    }

    #[test]
    fn spawn_rectangles_clip_at_world_edges_and_deduplicate_personal_and_team_points() {
        let world =
            World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec()).unwrap();
        let mut data = world.world_data().unwrap();
        data.spawn = [0, 0];
        let expected: Vec<_> = (0..3).flat_map(|x| (0..2).map(move |y| [x, y])).collect();
        assert_eq!(initial_sections(&data, [i32::MAX, i32::MIN], 255), expected);
        data.progression[9] |= 32;
        data.extra_spawns = vec![[0, 0], [410, 465]];
        let team = initial_sections(&data, [-1, -1], 1);
        assert_eq!(team, initial_sections(&data, [410, 465], 1));
        assert_eq!(team.len(), 30);
        assert_eq!(team.last(), Some(&[5, 5]));
    }
    #[test]
    fn rain_countdown_survives_a_checkpoint_before_expiration() -> Result<(), Error> {
        let source = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
        let rain = terraria_world::RainState {
            raining: true,
            remaining: 12,
            intensity: 0.6,
        };
        let source = source.checkpoint_with_world_changes(
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            SavedWorldChanges {
                rain: Some(rain),
                ..SavedWorldChanges::default()
            },
        )?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("rain.wld");
        source.save(&path)?;
        let world = LoadedWorld::new(source)?;
        let mut random = terraria_world::WorldRandom::new(1);
        for _ in 0..5 {
            assert_eq!(world.advance_time(&mut random), (None, None));
        }
        assert!(world.save_changes(&path, &mut Checkpoint::default())?);
        let saved = World::load(&path)?;
        assert_eq!(
            saved.join_state()?.rain,
            terraria_world::RainState {
                remaining: 7,
                ..rain
            }
        );
        let world = LoadedWorld::new(saved)?;
        for _ in 0..6 {
            assert_eq!(world.advance_time(&mut random), (None, None));
        }
        let (Some(Packet::WorldData(info)), None) = world.advance_time(&mut random) else {
            panic!("rain expiration did not broadcast a world-data update");
        };
        assert_eq!(info.rain, 0.);
        Ok(())
    }
}
