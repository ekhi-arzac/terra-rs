//! Verify shared banner milestones, claims, and checkpoint state.
use super::{Result, npc_combat, peers::observe};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};
use terraria_network::{read_frame, write_packet};
use terraria_protocol::{
    BESTIARY_MODULE, BannerState, BestiaryUpdate, NetworkText, NpcStrike, Packet,
};
use terraria_world::{SavedWorldChanges, World};
use tokio::net::TcpStream;

const BLUE: i16 = 69;
const RAINBOW: i16 = 157;

fn fixture() -> Result<World> {
    let world = npc_combat::fixture()?;
    let mut banners = world.join_state()?.banners;
    let mut bestiary = world.bestiary().clone();
    bestiary.kills.insert("BlueSlime".into(), 127);
    for banner in [BLUE, RAINBOW] {
        banners.kills[banner as usize] = 49;
        banners.claimable[banner as usize] = 0;
    }
    Ok(world.checkpoint_with_world_changes(
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        SavedWorldChanges {
            banners: Some(&banners),
            bestiary: Some(&bestiary),
            ..Default::default()
        },
    )?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "banners.wld")
}

fn banner_snapshot(log: &[Packet]) -> Result<&BannerState> {
    log.iter()
        .rev()
        .find_map(|packet| match packet {
            Packet::BannerState(banners) => Some(banners.as_ref()),
            _ => None,
        })
        .ok_or_else(|| "missing banner state".into())
}

fn check_state(state: &BannerState, blue: u16) -> Result<()> {
    for (id, claimable) in [(BLUE, blue), (RAINBOW, 1)] {
        let index = id as usize;
        if (state.kills[index], state.claimable[index]) != (50, claimable) {
            return Err(format!(
                "banner {id} expected 50 kills and {claimable} claimable, got {} kills and {} claimable",
                state.kills[index], state.claimable[index]
            ).into());
        }
    }
    Ok(())
}

pub(super) fn check_save(path: &Path) -> Result<()> {
    let world = World::load(path)?;
    check_state(&world.join_state()?.banners, 0)?;
    for (name, count) in [("BlueSlime", 128), ("RainbowSlime", 1)] {
        if world.bestiary().kills.get(name) != Some(&count) {
            return Err(format!("saved bestiary lacks {count} kills for {name}").into());
        }
    }
    Ok(())
}

async fn next_progress(socket: &mut TcpStream, include_milestones: bool) -> Result<Packet> {
    loop {
        let frame = read_frame(socket)
            .await?
            .ok_or("EOF watching banner progress")?;
        if frame.id == 2 {
            return Err("server disconnected a banner observer".into());
        }
        if frame.id == 82
            && (frame.payload.starts_with(&[11, 0])
                || (include_milestones
                    && (frame.payload.starts_with(&[1, 0])
                        || frame.payload.starts_with(&BESTIARY_MODULE.to_le_bytes()))))
        {
            return Ok(Packet::decode(&frame)?);
        }
    }
}

async fn see_milestone(
    socket: &mut TcpStream,
    banner: i16,
    name_key: &str,
    bestiary: Packet,
) -> Result<()> {
    let kills = Packet::BannerKills { banner, count: 50 };
    let claims = Packet::BannerClaimCount { banner, count: 1 };
    let (mut tally, mut available, mut announcement, mut recorded) = (false, false, false, false);
    while !tally || !available || !announcement || !recorded {
        let packet = next_progress(socket, true).await?;
        tally |= packet == kills;
        available |= packet == claims;
        recorded |= packet == bestiary;
        if let Packet::ChatMessage {
            text: NetworkText::Key(key, args),
            color,
            author,
        } = packet
            && key == "Game.EnemiesDefeatedByAnnouncement"
        {
            if color != [250, 250, 0]
                || author != 255
                || !matches!(args.as_slice(), [NetworkText::Literal(_), NetworkText::Literal(count), NetworkText::Key(npc, _)]
                    if count == "50" && npc == name_key)
            {
                return Err(format!(
                    "invalid banner announcement {args:?}, author {author}, color {color:?}"
                )
                .into());
            }
            announcement = true;
        }
    }
    Ok(())
}

async fn claim_result(socket: &mut TcpStream) -> Result<u16> {
    let (mut resolved, mut paid, mut shared) = (0, 0, false);
    while resolved < 2 || !shared {
        match next_progress(socket, false).await? {
            Packet::BannerClaimCount {
                banner: BLUE,
                count: 0,
            } => shared = true,
            Packet::BannerClaimResult {
                banner: BLUE,
                count,
                granted,
            } => {
                resolved += count;
                paid += if granted { count } else { 0 };
            }
            _ => {}
        }
    }
    if resolved != 2 || paid > 1 {
        return Err("unexpected resolution of a two-banner request".into());
    }
    Ok(paid)
}

pub(super) async fn run(addr: SocketAddr, password: Option<&str>) -> Result<()> {
    let mut initial = Vec::new();
    let (mut first, _) = npc_combat::join(addr, password, &mut initial).await?;
    let (mut second, _) = npc_combat::join(addr, password, &mut Vec::new()).await?;
    if !initial.contains(&Packet::Bestiary(BestiaryUpdate::Kills {
        npc: 1,
        count: 127,
    })) {
        return Err("loaded Blue Slime bestiary count was absent during entry".into());
    }
    for (kind, banner, npc_name, count) in [
        (1, BLUE, "NPCName.BlueSlime", 128),
        (244, RAINBOW, "NPCName.RainbowSlime", 1),
    ] {
        let npc = npc_combat::last_npc(&initial, i32::from(kind)).ok_or("missing saved slime")?;
        let hit = Packet::NpcStrike(NpcStrike {
            slot: npc.slot,
            generation: npc.generation,
            damage: 500,
            direction: 1,
            critical: false,
            knockback: 0.,
        });
        write_packet(&mut first, &hit).await?;
        observe(&mut first, &Packet::NpcDamageAck).await?;
        let progress = Packet::Bestiary(BestiaryUpdate::Kills { npc: kind, count });
        see_milestone(&mut first, banner, npc_name, progress.clone()).await?;
        see_milestone(&mut second, banner, npc_name, progress).await?;
    }
    let mut snapshot = Vec::new();
    let (mut late, _) = npc_combat::join(addr, password, &mut snapshot).await?;
    check_state(banner_snapshot(&snapshot)?, 1)?;
    for (npc, count) in [(1, 128), (244, 1)] {
        if !snapshot.contains(&Packet::Bestiary(BestiaryUpdate::Kills { npc, count })) {
            return Err(format!("late entry missed bestiary count for NPC {npc}").into());
        }
    }

    let request = Packet::BannerClaim {
        banner: BLUE,
        count: 2,
    };
    tokio::try_join!(
        write_packet(&mut first, &request),
        write_packet(&mut second, &request)
    )?;
    let (first_paid, second_paid) =
        tokio::try_join!(claim_result(&mut first), claim_result(&mut second))?;
    if first_paid + second_paid != 1 {
        return Err("the players claimed the same shared banner".into());
    }
    loop {
        if next_progress(&mut late, false).await?
            == (Packet::BannerClaimCount {
                banner: BLUE,
                count: 0,
            })
        {
            break;
        }
    }
    drop(late);
    snapshot.clear();
    let (_later, _) = npc_combat::join(addr, password, &mut snapshot).await?;
    check_state(banner_snapshot(&snapshot)?, 0)?;
    println!(
        "Verified shared bestiary counts, both 50-kill banner milestones and a single grant across competing claims."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::{net::TcpListener, sync::oneshot, time::timeout};

    #[tokio::test]
    async fn players_share_and_save_banner_milestones_and_claims() -> Result<()> {
        let world = fixture()?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("banners.wld");
        world.save(&path)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let (stop, closed) = oneshot::channel();
        let server = tokio::spawn(terraria_network::serve_with_save(
            listener,
            4.try_into()?,
            String::new(),
            Some(world),
            Some(path.clone()),
            async {
                let _ = closed.await;
            },
        ));
        timeout(Duration::from_secs(8), run(addr, None)).await??;
        stop.send(())
            .map_err(|_| "server stopped before shutdown")?;
        server.await??;
        check_save(&path)
    }
}
