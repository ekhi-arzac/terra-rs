use super::{
    AnglerState, Chest, Error, Npc, RainState, SECTION_COUNT, Sign, Tile, World, WorldClock,
};
use crate::{BestiaryState, SavedTownHome, bestiary::BESTIARY_SECTION};
use bytes::{BufMut, BytesMut};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::Path,
};
use terraria_binary::{Reader, tiles};

#[derive(Clone, Copy, Debug)]
pub struct ChestStack {
    pub stack: i16,
    pub prefix: u8,
    pub item: i16,
}

#[derive(Default)]
pub struct SavedWorldChanges<'a> {
    pub clock: Option<WorldClock>,
    pub rain: Option<RainState>,
    pub angler: Option<&'a AnglerState>,
    pub non_town_npcs: Option<&'a [Npc]>,
    pub banners: Option<&'a terraria_protocol::BannerState>,
    pub bestiary: Option<&'a BestiaryState>,
    pub town_homes: Option<&'a BTreeMap<u8, SavedTownHome>>,
}

impl World {
    /// Build a new validated image of the original world version and preserve opaque sections verbatim.
    pub fn with_edits(
        &self,
        blocks: &BTreeMap<[i16; 2], Tile>,
        slots: &BTreeMap<(i16, u8), ChestStack>,
    ) -> Result<World, Error> {
        self.with_chest_names(blocks, slots, &BTreeMap::new())
    }

    pub fn with_chest_names(
        &self,
        blocks: &BTreeMap<[i16; 2], Tile>,
        slots: &BTreeMap<(i16, u8), ChestStack>,
        names: &BTreeMap<i16, String>,
    ) -> Result<World, Error> {
        self.with_changes(
            blocks,
            slots,
            names,
            &BTreeMap::new(),
            &BTreeMap::new(),
            SavedWorldChanges::default(),
        )
    }

    /// Container positions survive file compaction; network slot numbers are session-local.
    pub fn with_containers(
        &self,
        blocks: &BTreeMap<[i16; 2], Tile>,
        containers: &BTreeMap<(i32, i32), Option<Chest>>,
    ) -> Result<World, Error> {
        self.with_changes(
            blocks,
            &BTreeMap::new(),
            &BTreeMap::new(),
            containers,
            &BTreeMap::new(),
            SavedWorldChanges::default(),
        )
    }

    pub fn checkpoint(
        &self,
        blocks: &BTreeMap<[i16; 2], Tile>,
        containers: &BTreeMap<(i32, i32), Option<Chest>>,
        clock: WorldClock,
    ) -> Result<World, Error> {
        self.checkpoint_with_signs(blocks, containers, &BTreeMap::new(), clock)
    }

    pub fn checkpoint_with_signs(
        &self,
        blocks: &BTreeMap<[i16; 2], Tile>,
        containers: &BTreeMap<(i32, i32), Option<Chest>>,
        signs: &BTreeMap<i16, Sign>,
        clock: WorldClock,
    ) -> Result<World, Error> {
        let mut by_position = BTreeMap::new();
        let mut added = self.signs.len();
        for (&index, sign) in signs {
            let index = usize::try_from(index).map_err(|_| Error::Invalid("sign index"))?;
            if index == added {
                added += 1;
            } else if self
                .signs
                .get(index)
                .is_none_or(|original| original.position != sign.position)
            {
                return Err(Error::Invalid("sign edit index or position"));
            }
            by_position.insert(sign.position, Some(sign.clone()));
        }
        self.checkpoint_with_state(blocks, containers, &by_position, clock, None)
    }

    pub fn checkpoint_with_state(
        &self,
        blocks: &BTreeMap<[i16; 2], Tile>,
        containers: &BTreeMap<(i32, i32), Option<Chest>>,
        signs: &BTreeMap<(i32, i32), Option<Sign>>,
        clock: WorldClock,
        angler: Option<&AnglerState>,
    ) -> Result<World, Error> {
        self.checkpoint_with_world_changes(
            blocks,
            containers,
            signs,
            SavedWorldChanges {
                clock: Some(clock),
                angler,
                ..Default::default()
            },
        )
    }

    pub fn checkpoint_with_world_changes(
        &self,
        blocks: &BTreeMap<[i16; 2], Tile>,
        containers: &BTreeMap<(i32, i32), Option<Chest>>,
        signs: &BTreeMap<(i32, i32), Option<Sign>>,
        state: SavedWorldChanges<'_>,
    ) -> Result<World, Error> {
        self.with_changes(
            blocks,
            &BTreeMap::new(),
            &BTreeMap::new(),
            containers,
            signs,
            state,
        )
    }

    /// Replace the saved non-town records while retaining the other NPC data.
    pub fn with_non_town_npcs(&self, npcs: &[Npc]) -> Result<World, Error> {
        self.with_changes(
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            SavedWorldChanges {
                non_town_npcs: Some(npcs),
                ..Default::default()
            },
        )
    }

    fn with_changes(
        &self,
        blocks: &BTreeMap<[i16; 2], Tile>,
        slots: &BTreeMap<(i16, u8), ChestStack>,
        names: &BTreeMap<i16, String>,
        containers: &BTreeMap<(i32, i32), Option<Chest>>,
        signs: &BTreeMap<(i32, i32), Option<Sign>>,
        state: SavedWorldChanges<'_>,
    ) -> Result<World, Error> {
        if names.iter().any(|(&index, name)| {
            self.chests.get(index as usize).is_none() || name.encode_utf16().count() > 20
        }) {
            return Err(Error::Invalid("chest rename"));
        }
        let mut out = BytesMut::with_capacity(self.data.len());
        self.write_header(&mut out, &state)?;
        let mut offsets = self.offsets;
        offsets[1] = out.len();
        if blocks.is_empty() && slots.is_empty() && names.is_empty() && containers.is_empty() {
            if signs.is_empty()
                && state.non_town_npcs.is_none()
                && state.bestiary.is_none()
                && state.town_homes.is_none()
                && offsets[1] == self.offsets[1]
            {
                out.extend_from_slice(&self.data[self.offsets[1]..]);
                return self.validate_revision(out);
            }
            out.extend_from_slice(&self.data[self.offsets[1]..self.offsets[2]]);
            offsets[2] = out.len();
            out.extend_from_slice(&self.data[self.offsets[2]..self.offsets[3]]);
            return self.finish_sections(out, offsets, signs, &state);
        }
        for (x, column) in self.columns.windows(2).enumerate() {
            let raw = &self.data[column[0]..column[1]];
            let x = i16::try_from(x).map_err(|_| Error::Invalid("save column"))?;
            let mut edits = blocks.range([x, 0]..=[x, i16::MAX]).peekable();
            if edits.peek().is_none() {
                out.extend_from_slice(raw);
                continue;
            }
            let mut r = Reader(raw);
            let mut row = 0;
            let important = &self.data[self.important.clone()];
            while !r.0.is_empty() {
                let before = r.0;
                let (tile, count) = tiles::read_run(&mut r, important, self.type_count)?;
                let end = row + count;
                if edits.peek().is_some_and(|(pos, _)| (pos[1] as u32) < end) {
                    while let Some((&[_, y], changed)) =
                        edits.next_if(|(pos, _)| (pos[1] as u32) < end)
                    {
                        let y = y as u32;
                        if y > row {
                            tiles::write_run(
                                &mut out,
                                tile,
                                (y - row) as u16,
                                important,
                                self.type_count,
                            )?;
                        }
                        tiles::write_run(&mut out, *changed, 1, important, self.type_count)?;
                        row = y + 1;
                    }
                    if row < end {
                        tiles::write_run(
                            &mut out,
                            tile,
                            (end - row) as u16,
                            important,
                            self.type_count,
                        )?;
                    }
                } else {
                    out.extend_from_slice(&before[..before.len() - r.0.len()]);
                }
                row = end;
            }
        }
        if blocks.keys().any(|&[x, y]| {
            x < 0 || y < 0 || x as u32 >= self.meta.width || y as u32 >= self.meta.height
        }) {
            return Err(Error::Invalid("save tile coordinate"));
        }
        offsets[2] = out.len();
        let mut r = Reader(&self.data[self.offsets[2]..self.offsets[3]]);
        r.i16()?;
        let count_offset = out.len();
        out.put_i16_le(0);
        let mut count = 0;
        let mut replacements: BTreeMap<_, _> = containers.iter().collect();
        let mut written = 0;
        for (index, chest) in self.chests.iter().enumerate() {
            let header = r.0;
            let position = r.bytes(8)?;
            r.string()?;
            let capacity = r.i32()?;
            if let Some(update) = replacements.remove(&chest.position) {
                r.bytes(chest.capacity as usize * 2 + chest.items.len() * 5)?;
                if let Some(new) = update {
                    write_container(&mut out, chest.position, new, self)?;
                    count += 1;
                }
                continue;
            }
            count += 1;
            if let Some(name) = names.get(&(index as i16)) {
                out.extend_from_slice(position);
                terraria_binary::put_string(&mut out, name);
                out.put_i32_le(capacity);
            } else {
                out.extend_from_slice(&header[..header.len() - r.0.len()]);
            }
            for slot in 0..chest.capacity {
                let before = r.0;
                if r.i16()? != 0 {
                    r.bytes(5)?;
                }
                let changed = u8::try_from(slot)
                    .ok()
                    .and_then(|slot| slots.get(&(index as i16, slot)));
                if let Some(&ChestStack {
                    stack,
                    prefix,
                    item,
                }) = changed
                {
                    if stack < 0 || !(0..6196).contains(&item) || (stack == 0) != (item == 0) {
                        return Err(Error::Invalid("save chest item"));
                    }
                    out.put_i16_le(stack);
                    if stack > 0 {
                        out.put_i32_le(item.into());
                        out.put_u8(prefix);
                    }
                    written += 1;
                } else {
                    out.extend_from_slice(&before[..before.len() - r.0.len()]);
                }
            }
        }
        for (&pos, update) in replacements {
            if let Some(new) = update {
                write_container(&mut out, pos, new, self)?;
                count += 1;
            }
        }
        if count > 8000 {
            return Err(Error::Invalid("chest count"));
        }
        out[count_offset..count_offset + 2].copy_from_slice(&(count as i16).to_le_bytes());
        if written != slots.len() {
            return Err(Error::Invalid("save chest slot"));
        }
        self.finish_sections(out, offsets, signs, &state)
    }

    fn write_header(
        &self,
        out: &mut BytesMut,
        changes: &SavedWorldChanges<'_>,
    ) -> Result<(), Error> {
        out.extend_from_slice(&self.data[..self.offsets[1]]);
        if changes.clock.is_none()
            && changes.rain.is_none()
            && changes.angler.is_none()
            && changes.banners.is_none()
        {
            return Ok(());
        }
        let state = self.join_state()?;
        if let Some(clock) = changes.clock {
            if !clock.time.is_finite() {
                return Err(Error::Invalid("non-finite world time"));
            }
            state.clock_offsets.write(out, clock);
        }
        if let Some(rain) = changes.rain {
            if !rain.intensity.is_finite() {
                return Err(Error::Invalid("non-finite rain intensity"));
            }
            state.clock_offsets.write_rain(out, rain);
        }
        if let Some(banners) = changes.banners {
            self.write_banners(out, &state, banners);
        }
        if let Some(angler) = changes.angler {
            let range = state.angler_range;
            let tail = out.split_off(range.end + 5);
            let saved_flag = out[range.end];
            out.truncate(range.start);
            out.put_i32_le(
                angler
                    .completed
                    .len()
                    .try_into()
                    .map_err(|_| Error::Invalid("angler count"))?,
            );
            for name in &angler.completed {
                terraria_binary::put_string(out, name);
            }
            out.put_u8(saved_flag);
            out.put_i32_le(angler.quest);
            out.unsplit(tail);
        }
        Ok(())
    }

    fn write_banners(
        &self,
        out: &mut BytesMut,
        state: &crate::JoinState,
        banners: &terraria_protocol::BannerState,
    ) {
        let kills = &state.banner_kills;
        let claims = &state.banner_claims;
        let kills_extra = (kills.start + banners.kills.len() * 4).min(kills.end);
        let claims_extra = (claims.start + banners.claimable.len() * 2).min(claims.end);
        let tail = out.split_off(claims.end);
        out.truncate(kills.start - 2);
        out.put_i16_le((banners.kills.len() + (kills.end - kills_extra) / 4) as i16);
        for &kill_count in &banners.kills {
            out.put_i32_le(kill_count);
        }
        out.extend_from_slice(&self.data[kills_extra..kills.end]);
        out.put_i16_le((banners.claimable.len() + (claims.end - claims_extra) / 2) as i16);
        for &claim_count in &banners.claimable {
            out.put_u16_le(claim_count);
        }
        out.extend_from_slice(&self.data[claims_extra..claims.end]);
        out.unsplit(tail);
    }

    fn finish_sections(
        &self,
        mut out: BytesMut,
        mut offsets: [usize; SECTION_COUNT + 1],
        signs: &BTreeMap<(i32, i32), Option<Sign>>,
        state: &SavedWorldChanges<'_>,
    ) -> Result<World, Error> {
        offsets[3] = out.len();
        if signs.is_empty() {
            out.extend_from_slice(&self.data[self.offsets[3]..self.offsets[4]]);
        } else {
            self.write_signs(&mut out, signs)?;
        }
        offsets[4] = out.len();
        self.write_town_npcs(&mut out, state.town_homes)?;
        if let Some(npcs) = state.non_town_npcs {
            self.write_non_town_npcs(&mut out, npcs)?;
        } else {
            out.extend_from_slice(&self.data[self.non_town_npc_start..self.offsets[5]]);
        }
        for (i, offset) in offsets.iter_mut().enumerate().take(SECTION_COUNT).skip(5) {
            *offset = out.len();
            if i == 7
                && let Some(homes) = state.town_homes
            {
                self.write_town_rooms(&mut out, homes)?;
            } else if i == BESTIARY_SECTION
                && let Some(bestiary) = state.bestiary
            {
                bestiary.write(&mut out)?;
            } else {
                out.extend_from_slice(&self.data[self.offsets[i]..self.offsets[i + 1]]);
            }
        }
        for (field, &offset) in out[26..26 + 4 * SECTION_COUNT]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&offsets)
        {
            field.copy_from_slice(
                &i32::try_from(offset)
                    .map_err(|_| Error::Invalid("save file size"))?
                    .to_le_bytes(),
            );
        }
        self.validate_revision(out)
    }

    fn write_town_npcs(
        &self,
        out: &mut BytesMut,
        homes: Option<&BTreeMap<u8, SavedTownHome>>,
    ) -> Result<(), Error> {
        let start = out.len();
        out.extend_from_slice(&self.data[self.offsets[4]..self.non_town_npc_start]);
        for (&slot, edit) in homes.into_iter().flatten() {
            let offsets = self
                .town_home_offsets
                .get(usize::from(slot))
                .ok_or(Error::Invalid("saved housing slot"))?;
            let position = start + offsets.home;
            out[position] = u8::from(edit.homeless);
            for (axis, value) in edit.position.into_iter().enumerate() {
                let at = position + 1 + axis * 4;
                out[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            if !edit.homeless {
                out[start + offsets.despawn] = 0;
            }
        }
        Ok(())
    }

    fn write_town_rooms(
        &self,
        out: &mut BytesMut,
        homes: &BTreeMap<u8, SavedTownHome>,
    ) -> Result<(), Error> {
        let assignments: BTreeMap<_, _> = homes
            .iter()
            .map(|(&slot, home)| (self.npcs[usize::from(slot)].kind, home.assignment))
            .collect();
        let mut rooms = self.town_room_assignments()?;
        rooms.retain(|(kind, _)| !assignments.contains_key(kind));
        rooms.extend(
            assignments
                .into_iter()
                .filter_map(|(kind, pos)| Some((kind, pos?))),
        );
        out.put_i32_le(i32::try_from(rooms.len()).map_err(|_| Error::Invalid("town room count"))?);
        for (kind, position) in rooms {
            out.put_i32_le(kind);
            for axis in position {
                out.put_i32_le(axis);
            }
        }
        Ok(())
    }

    fn write_non_town_npcs(&self, out: &mut BytesMut, npcs: &[Npc]) -> Result<(), Error> {
        let towns = self.town_home_offsets.len();
        if npcs.len() > usize::from(terraria_protocol::MAX_NPCS) - towns {
            return Err(Error::Invalid("saved NPC slot limit"));
        }
        for npc in npcs {
            if npc.town.is_some() || !npc.position.iter().all(|n| n.is_finite()) {
                return Err(Error::Invalid("non-town NPC record"));
            }
            out.put_u8(1);
            out.put_i32_le(npc.kind);
            for value in npc.position {
                out.put_f32_le(value);
            }
        }
        out.put_u8(0);
        Ok(())
    }

    fn write_signs(
        &self,
        out: &mut BytesMut,
        edits: &BTreeMap<(i32, i32), Option<Sign>>,
    ) -> Result<(), Error> {
        for (&(x, y), sign) in edits {
            if x < 0
                || y < 0
                || x as u32 >= self.meta.width
                || y as u32 >= self.meta.height
                || sign.as_ref().is_some_and(|sign| sign.position != (x, y))
            {
                return Err(Error::Invalid("sign position"));
            }
        }
        let mut remaining: BTreeMap<_, _> = edits
            .iter()
            .map(|(&pos, sign)| (pos, sign.as_ref()))
            .collect();
        let mut signs = Vec::new();
        for original in &self.signs {
            if let Some(replacement) = remaining.remove(&original.position) {
                signs.extend(replacement);
            } else if !edits.contains_key(&original.position) {
                signs.push(original);
            }
        }
        signs.extend(remaining.into_values().flatten());
        if signs.len() > 32000 {
            return Err(Error::Invalid("sign count"));
        }
        out.put_i16_le(signs.len() as i16);
        for sign in signs {
            terraria_binary::put_string(out, &sign.text);
            out.put_i32_le(sign.position.0);
            out.put_i32_le(sign.position.1);
        }
        Ok(())
    }

    fn validate_revision(&self, mut out: BytesMut) -> Result<World, Error> {
        out[12..16].copy_from_slice(&self.meta.revision.wrapping_add(1).to_le_bytes());
        World::parse(out.into())
    }

    fn matches_file(&self, file: &mut File) -> io::Result<bool> {
        if file.metadata()?.len() != self.data.len() as u64 {
            return Ok(false);
        }
        let mut buf = [0; 16384];
        for chunk in self.data.chunks(buf.len()) {
            file.read_exact(&mut buf[..chunk.len()])?;
            if &buf[..chunk.len()] != chunk {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Keep up to three preceding images before publishing a new world revision.
    pub fn publish_edits(&self, edited: &World, path: &Path) -> Result<(), Error> {
        let mut current = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)?;
        current.try_lock().map_err(std::io::Error::from)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let fd = current.metadata()?;
            let at_path = std::fs::metadata(path)?;
            if (fd.dev(), fd.ino()) != (at_path.dev(), at_path.ino()) {
                return Err(Error::Invalid("world file replaced during save"));
            }
        }
        if !self.matches_file(&mut current)? {
            return Err(Error::Invalid(
                "world file changed since the last load or save",
            ));
        }
        let mut backup = path.as_os_str().to_owned();
        backup.push(".terra-rs.bak");
        let backup = Path::new(&backup);
        match File::open(backup) {
            Ok(mut previous) => {
                if self.matches_file(&mut previous)? {
                    return edited.save(path);
                }
                drop(previous);
                // Alternating slots retain the two preceding backups. A retry after
                // publishing the backup recognizes the same bytes and skips rotation.
                let mut older = backup.as_os_str().to_owned();
                older.push(if self.meta.revision.is_multiple_of(2) {
                    ".even"
                } else {
                    ".odd"
                });
                fs::rename(backup, older)?;
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        self.save(backup)?;
        edited.save(path)
    }
}

fn write_container(
    out: &mut BytesMut,
    pos: (i32, i32),
    chest: &Chest,
    world: &World,
) -> Result<(), Error> {
    if pos != chest.position
        || !(0..world.meta.width as i32).contains(&pos.0)
        || !(0..world.meta.height as i32).contains(&pos.1)
        || chest.capacity > 256
    {
        return Err(Error::Invalid("edited chest bounds"));
    }
    out.put_i32_le(pos.0);
    out.put_i32_le(pos.1);
    terraria_binary::put_string(out, &chest.name);
    out.put_i32_le(chest.capacity as i32);
    let mut items = chest.items.iter().peekable();
    for slot in 0..chest.capacity {
        if let Some(item) = items.next_if(|item| item.slot == slot) {
            if item.stack <= 0 || item.item_type <= 0 {
                return Err(Error::Invalid("edited chest item"));
            }
            out.put_i16_le(item.stack);
            out.put_i32_le(item.item_type);
            out.put_u8(item.prefix);
        } else {
            out.put_i16_le(0);
        }
    }
    if items.next().is_some() {
        return Err(Error::Invalid("edited chest slot order"));
    }
    Ok(())
}
