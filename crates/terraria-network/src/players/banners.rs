//! Relay banner milestones and serialize claims through the roster owner.
use super::Roster;
use crate::terrain::BANNER_INTERVAL;
use bytes::BytesMut;
use terraria_protocol::{Error, NetworkText, Packet};

impl Roster {
    pub(super) fn record_enemy_kill(
        &mut self,
        player: u8,
        npc: i16,
        saved_slot: Option<u8>,
    ) -> Result<(), Error> {
        let identity = match npc {
            -3 => Some((119, "NPCName.GreenSlime")),
            1 => Some((69, "NPCName.BlueSlime")),
            244 => Some((157, "NPCName.RainbowSlime")),
            _ => None,
        };
        let Some(world) = &self.world else {
            return Ok(());
        };
        let progress = world.record_enemy_kill(saved_slot, identity.map(|(banner, _)| banner), npc);
        let mut batch = BytesMut::new();
        if let Some(update) = progress.bestiary {
            batch.extend_from_slice(&Packet::Bestiary(update).encode()?);
        }
        let (Some((banner, name)), Some((count, claim_count))) = (identity, progress.banner) else {
            if !batch.is_empty() {
                self.send(None, batch.freeze());
            }
            return Ok(());
        };
        batch.extend_from_slice(&Packet::BannerKills { banner, count }.encode()?);
        if let Some(count) = claim_count {
            batch.extend_from_slice(&Packet::BannerClaimCount { banner, count }.encode()?);
        }
        if count > 0 && count % BANNER_INTERVAL == 0 {
            let mut args = vec![
                NetworkText::Literal(count.to_string()),
                NetworkText::key(name),
            ];
            let key = if let Some(name) = self
                .peers
                .get(&player)
                .and_then(|peer| peer.character.appearance.as_ref())
            {
                args.insert(0, NetworkText::Literal(name.name.clone()));
                "Game.EnemiesDefeatedByAnnouncement"
            } else {
                "Game.EnemiesDefeatedAnnouncement"
            };
            batch.extend_from_slice(
                &Packet::ChatMessage {
                    author: 255,
                    text: NetworkText::Key(key.into(), args),
                    color: [250, 250, 0],
                }
                .encode()?,
            );
        }
        self.send(None, batch.freeze());
        Ok(())
    }

    pub(super) fn claim_banner(
        &mut self,
        player: u8,
        banner: i16,
        count: u16,
    ) -> Result<(), Error> {
        let requested = count.max(1);
        let mut granted = 0;
        if let Some((amount, remaining)) = self
            .world
            .as_ref()
            .and_then(|world| world.claim_banner(banner, requested))
        {
            granted = amount;
            self.send(
                None,
                Packet::BannerClaimCount {
                    banner,
                    count: remaining,
                }
                .encode()?,
            );
        }
        if let Some(peer) = self.peers.get_mut(&player) {
            let mut reply = BytesMut::new();
            if granted > 0 {
                reply.extend_from_slice(
                    &Packet::BannerClaimResult {
                        banner,
                        count: granted,
                        granted: true,
                    }
                    .encode()?,
                );
            }
            if granted < requested {
                reply.extend_from_slice(
                    &Packet::BannerClaimResult {
                        banner,
                        count: requested - granted,
                        granted: false,
                    }
                    .encode()?,
                );
            }
            peer.queue(reply.freeze());
        }
        Ok(())
    }
}
