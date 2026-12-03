//! Shared banner progress for NPCs with a verified release-329 tally.
use super::{BANNER_INTERVAL, LoadedWorld, SavedNpcEdit};

impl LoadedWorld {
    pub(crate) fn record_enemy_kill(
        &self,
        saved_npc: Option<u8>,
        banner: Option<i16>,
    ) -> Option<(i32, Option<u16>)> {
        let mut edits = self.edits.write().unwrap();
        let banner = banner
            .and_then(|id| usize::try_from(id).ok())
            .and_then(|index| {
                let kills = edits.banners.kills.get_mut(index)?;
                let previous = *kills;
                *kills = kills.saturating_add(1);
                if *kills == previous {
                    return None;
                }
                let count = *kills;
                let claimable = &mut edits.banners.claimable[index];
                let claim_count = if count > 0 && count % BANNER_INTERVAL == 0 && *claimable < 9999
                {
                    *claimable += 1;
                    Some(*claimable)
                } else {
                    None
                };
                Some((count, claim_count))
            });
        if banner.is_some() || saved_npc.is_some() {
            edits.revision += 1;
        }
        if banner.is_some() {
            edits.banner_revision = edits.revision;
        }
        if let Some(slot) = saved_npc {
            let revision = edits.revision;
            edits.saved_npc_edits.insert(
                slot,
                SavedNpcEdit {
                    revision,
                    position: None,
                },
            );
        }
        banner
    }

    pub(crate) fn claim_banner(&self, banner: i16, requested: u16) -> Option<(u16, u16)> {
        let mut edits = self.edits.write().unwrap();
        let available = edits
            .banners
            .claimable
            .get_mut(usize::try_from(banner).ok()?)?;
        let granted = (*available).min(requested);
        if granted == 0 {
            return None;
        }
        *available -= granted;
        let remaining = *available;
        edits.revision += 1;
        edits.banner_revision = edits.revision;
        Some((granted, remaining))
    }
}
