use super::Roster;
use bytes::BytesMut;
use terraria_protocol::{Error, Packet, ProjectileRemove, ProjectileSync};

const MAX_PROJECTILES: usize = 1_000;

// The installed release marks these grapples and fishing bobbers as net-important.
fn snapshot_on_entry(kind: i16) -> bool {
    matches!(
        kind,
        13 | 73..=74 | 165 | 230..=235 | 315 | 322 | 331..=332 | 360..=366 | 372
            | 381..=382 | 396 | 403 | 446 | 486..=489 | 646..=649 | 652 | 753 | 760
            | 775 | 865 | 935 | 986..=993
    )
}

pub(super) fn removal(shot: ProjectileSync) -> Packet {
    Packet::ProjectileRemove(ProjectileRemove {
        key: shot.key,
        position: shot.position,
    })
}

impl Roster {
    pub(super) fn update_projectile(
        &mut self,
        slot: u8,
        mut shot: ProjectileSync,
    ) -> Result<(), Error> {
        if shot.key.spawner != slot
            || !(matches!(shot.kind, 1 | 14 | crate::trees::FERTILIZER)
                || snapshot_on_entry(shot.kind))
        {
            return Ok(());
        }
        let index = (slot, shot.key.index);
        if self.projectiles.len() >= MAX_PROJECTILES && !self.projectiles.contains_key(&index) {
            return Ok(());
        }
        if shot.kind == crate::trees::FERTILIZER {
            shot.ai[0] = self
                .projectiles
                .get(&index)
                .filter(|prior| prior.key == shot.key && prior.kind == shot.kind)
                .and_then(|prior| prior.ai[0]);
        }
        let bytes = Packet::ProjectileSync(shot).encode()?;
        if let Some(prior) = self.projectiles.insert(index, shot)
            && prior.key != shot.key
        {
            self.send(Some(slot), removal(prior).encode()?);
        }
        self.send(Some(slot), bytes);
        Ok(())
    }

    pub(super) fn remove_projectile(
        &mut self,
        slot: u8,
        shot: ProjectileRemove,
    ) -> Result<(), Error> {
        if shot.key.spawner != slot {
            return Ok(());
        }
        let index = (slot, shot.key.index);
        if self
            .projectiles
            .get(&index)
            .is_some_and(|live| live.key == shot.key)
        {
            self.projectiles.remove(&index);
        }
        self.send(Some(slot), Packet::ProjectileRemove(shot).encode()?);
        Ok(())
    }

    pub(super) fn clear_projectiles(&mut self, slot: u8) -> Result<(), Error> {
        let mut removed = BytesMut::new();
        for (_, shot) in self
            .projectiles
            .extract_if((slot, 0)..=(slot, u16::MAX), |_, _| true)
        {
            removed.extend_from_slice(&removal(shot).encode()?);
        }
        if !removed.is_empty() {
            self.send(None, removed.freeze());
        }
        Ok(())
    }

    pub(super) fn entry_projectiles(&self) -> Vec<ProjectileSync> {
        self.projectiles
            .values()
            .filter(|shot| snapshot_on_entry(shot.kind))
            .copied()
            .collect()
    }

    pub(super) fn projectile_snapshot(
        &self,
        early: &[ProjectileSync],
        bytes: &mut BytesMut,
    ) -> Result<(), Error> {
        for &shot in early.iter().filter(|shot| {
            self.projectiles
                .get(&(shot.key.spawner, shot.key.index))
                .is_none_or(|live| live.key != shot.key)
        }) {
            bytes.extend_from_slice(&removal(shot).encode()?);
        }
        for &shot in self.projectiles.values() {
            bytes.extend_from_slice(&Packet::ProjectileSync(shot).encode()?);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use terraria_protocol::ProjectileKey;

    #[test]
    fn the_projectile_limit_applies_across_players() -> Result<(), Error> {
        let mut roster = Roster::new(None, Default::default());
        let mut shot = ProjectileSync {
            key: ProjectileKey {
                spawner: 0,
                index: 0,
                generation: 1,
            },
            kind: 13,
            position: [100.; 2],
            velocity: [0.; 2],
            ai: [None; 3],
            banner: None,
            damage: None,
            knockback: None,
            original_damage: None,
        };
        for index in 0..MAX_PROJECTILES as u16 {
            shot.key.index = index;
            roster.update_projectile(0, shot)?;
        }
        shot.key.generation = 2;
        roster.update_projectile(0, shot)?;
        assert_eq!(roster.projectiles[&(0, shot.key.index)], shot);

        shot.key.spawner = 1;
        roster.update_projectile(1, shot)?;
        assert_eq!(roster.projectiles.len(), MAX_PROJECTILES);
        assert!(!roster.projectiles.contains_key(&(1, shot.key.index)));

        roster.clear_projectiles(0)?;
        roster.update_projectile(1, shot)?;
        assert_eq!(roster.entry_projectiles(), [shot]);
        Ok(())
    }
}
