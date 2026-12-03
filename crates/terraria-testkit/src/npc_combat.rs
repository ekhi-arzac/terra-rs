//! Observe hits, health and removal for world-loaded enemies.
use super::{
    Result,
    construction::send_edit,
    entry::NpcCapture,
    peers::{join_with_npcs, observe},
    resources::next,
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path, time::Duration};
use terraria_network::{read_frame, write_packet};
use terraria_protocol::{DroppedItem, Movement, NpcLife, NpcStrike, NpcSync, Packet, Vitals};
use terraria_world::{Npc, Tile, World};
use tokio::net::TcpStream;

const CASES: [(i32, i16, NpcLife); 2] = [(1, 8, NpcLife::Byte(11)), (244, 60, NpcLife::Short(306))];
const LEFT: i16 = 2104;
const FLOOR: i16 = 236;
const LOWER: i16 = 242;
const LOOT_CHEST: [i16; 2] = [2095, 232];

pub(super) fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut tiles = BTreeMap::new();
    let mut npcs = Vec::new();
    for (index, (kind, _, _)) in CASES.into_iter().enumerate() {
        let left = LEFT + index as i16 * 14;
        let floor = FLOOR;
        for x in left..=left + 11 {
            for y in floor - 8..=LOWER {
                let wall =
                    x == left || x == left + 11 || matches!(y, FLOOR | LOWER) || y == floor - 8;
                tiles.insert(
                    [x, y],
                    Tile {
                        block: wall.then_some(1),
                        ..Tile::default()
                    },
                );
            }
        }
        npcs.push(Npc {
            kind,
            position: [
                f32::from(left + 4) * 16.,
                f32::from(floor) * 16. - if kind == 1 { 18. } else { 42. },
            ],
            town: None,
        });
    }
    let updated = world.with_edits(&tiles, &BTreeMap::new())?;
    Ok(updated.with_non_town_npcs(&npcs)?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "npc-combat.wld")
}

pub(super) fn last_npc(log: &[Packet], kind: i32) -> Option<NpcSync> {
    log.iter().rev().find_map(|packet| match packet {
        Packet::NpcSync(npc) if i32::from(npc.kind) == kind => Some(*npc),
        _ => None,
    })
}

pub(super) async fn join(
    addr: SocketAddr,
    password: Option<&str>,
    log: &mut Vec<Packet>,
) -> Result<(TcpStream, u8)> {
    let (socket, slot, _, _) = join_with_npcs(addr, password, log, None, NpcCapture::All).await?;
    Ok((socket, slot))
}

async fn ignored_generation(
    sender: &mut TcpStream,
    observer: &mut TcpStream,
    player: u8,
    mut strike: NpcStrike,
) -> Result<()> {
    strike.generation = strike.generation.wrapping_add(1);
    let stale = Packet::NpcStrike(strike);
    let marker = Packet::Life(Vitals {
        player,
        current: 97,
        maximum: 100,
    });
    write_packet(sender, &stale).await?;
    observe(sender, &Packet::NpcDamageAck).await?;
    write_packet(sender, &marker).await?;
    loop {
        let frame = read_frame(observer)
            .await?
            .ok_or("EOF after stale NPC hit")?;
        match frame.id {
            2 => return Err("disconnected after stale NPC hit".into()),
            28 if Packet::decode(&frame)? == stale => return Err("relayed a stale NPC hit".into()),
            16 if Packet::decode(&frame)? == marker => return Ok(()),
            _ => {}
        }
    }
}

async fn strike(
    sender: &mut TcpStream,
    watchers: &mut [&mut TcpStream],
    strike: NpcStrike,
) -> Result<()> {
    let packet = Packet::NpcStrike(strike);
    write_packet(sender, &packet).await?;
    observe(sender, &Packet::NpcDamageAck).await?;
    for watcher in watchers {
        observe(watcher, &packet).await?;
    }
    Ok(())
}

async fn wait_for_death(socket: &mut TcpStream, hit: NpcStrike, life: NpcLife) -> Result<()> {
    loop {
        if let Packet::NpcSync(npc) = next(socket, 23).await?
            && (npc.slot, npc.generation) == (hit.slot, hit.generation)
            && npc.life == life
        {
            return Ok(());
        }
    }
}

pub(super) async fn run(addr: SocketAddr, password: Option<&str>) -> Result<()> {
    let mut log = Vec::new();
    let (mut first, first_player) = join(addr, password, &mut log).await?;
    let (mut second, _) = join(addr, password, &mut Vec::new()).await?;
    let mut expected = Vec::new();
    for (kind, damage, life) in CASES {
        let npc = last_npc(&log, kind).ok_or_else(|| format!("missing NPC type {kind}"))?;
        if npc.life != NpcLife::Full {
            return Err(format!("expected full life at entry, got {npc:?}").into());
        }
        let hit = NpcStrike {
            slot: npc.slot,
            generation: npc.generation,
            damage,
            knockback: 0.,
            direction: 1,
            critical: true,
        };
        ignored_generation(&mut first, &mut second, first_player, hit).await?;
        strike(&mut first, &mut [&mut second], hit).await?;
        expected.push((kind, life, hit));
    }
    log.clear();
    let (mut late, _) = join(addr, password, &mut log).await?;
    for (kind, life, hit) in expected {
        let observed = last_npc(&log, kind).ok_or("missing hurt NPC on late entry")?;
        if observed.life != life
            || observed.slot != hit.slot
            || observed.generation != hit.generation
        {
            return Err(format!("late NPC type {kind} expected {life:?}, got {observed:?}").into());
        }
        let lethal = NpcStrike {
            critical: false,
            damage: 500,
            direction: -1,
            ..hit
        };
        strike(&mut second, &mut [&mut first, &mut late], lethal).await?;
        let dead = if kind == 1 {
            NpcLife::Byte(0)
        } else {
            NpcLife::Short(0)
        };
        for socket in [&mut first, &mut second, &mut late] {
            wait_for_death(socket, lethal, dead).await?;
        }
    }
    drop(late);
    log.clear();
    let (_later, _) = join(addr, password, &mut log).await?;
    for (kind, _, _) in CASES {
        if last_npc(&log, kind).is_some() {
            return Err(format!("new entrant still saw the defeated NPC type {kind}").into());
        }
    }
    println!(
        "Verified strike acknowledgements, stale generations, two players' hits, late-entry life and NPC removal."
    );
    Ok(())
}

pub(super) async fn run_motion(
    addr: SocketAddr,
    password: Option<&str>,
    live_landing: bool,
) -> Result<()> {
    let mut log = Vec::new();
    let (mut hitter, _) = join(addr, password, &mut log).await?;
    let (mut observer, _) = join(addr, password, &mut Vec::new()).await?;
    let blue = last_npc(&log, 1).ok_or("missing loaded Blue Slime")?;
    let tap = NpcStrike {
        slot: blue.slot,
        generation: blue.generation,
        damage: 4,
        direction: 1,
        critical: false,
        knockback: 8.,
    };
    strike(&mut hitter, &mut [&mut observer], tap).await?;
    loop {
        if let Packet::NpcSync(npc) = next(&mut observer, 23).await?
            && npc.slot == blue.slot
            && npc.life == NpcLife::Byte(22)
            && npc.velocity[1] < -1.
        {
            break;
        }
    }
    for column in LEFT + 1..=LEFT + 10 {
        send_edit(&mut hitter, &mut observer, 0, [column, FLOOR], 0, |tile| {
            tile.block.is_none()
        })
        .await?;
    }
    let at_bottom = |npc: NpcSync| {
        npc.slot == blue.slot
            && npc.life == NpcLife::Byte(22)
            && npc.position[1] == f32::from(LOWER) * 16. - 18.
            && npc.velocity[1] == 0.
    };
    if live_landing {
        loop {
            if let Packet::NpcSync(npc) = next(&mut observer, 23).await?
                && at_bottom(npc)
            {
                break;
            }
        }
    }
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_millis(300)).await;
        log.clear();
        let (_late, _) = join(addr, password, &mut log).await?;
        if last_npc(&log, 1).is_some_and(at_bottom) {
            println!(
                "Verified live knockback, loss of terrain support and a late join on the lower floor."
            );
            return Ok(());
        }
    }
    Err(format!(
        "late entrant missed the settled slime: {:?}",
        last_npc(&log, 1)
    )
    .into())
}

pub(super) async fn run_loot(addr: SocketAddr, password: Option<&str>) -> Result<()> {
    let mut log = Vec::new();
    let (mut hitter, _) = join(addr, password, &mut log).await?;
    let (mut collector, player) = join(addr, password, &mut Vec::new()).await?;
    let mut drops = Vec::new();
    for (kind, rules) in [
        (1, &[(23, 1, 2)][..]),
        (244, &[(23, 1, 20), (662, 30, 60)][..]),
    ] {
        let npc = last_npc(&log, kind).ok_or("missing enemy for loot probe")?;
        let movement = Packet::Movement(Movement {
            player,
            flags: [64, 16, 0, 0],
            selected: 0,
            position: npc.position,
            velocity: None,
            mount: None,
            return_points: None,
            camera: None,
        });
        write_packet(&mut collector, &movement).await?;
        observe(&mut hitter, &movement).await?;

        let hit = Packet::NpcStrike(NpcStrike {
            slot: npc.slot,
            generation: npc.generation,
            damage: 500,
            knockback: 0.,
            direction: 1,
            critical: false,
        });
        write_packet(&mut hitter, &hit).await?;
        observe(&mut hitter, &Packet::NpcDamageAck).await?;
        let mut seen = BTreeMap::<i16, DroppedItem>::new();
        let mut defeated = false;
        while !defeated || seen.len() != rules.len() {
            let frame = read_frame(&mut collector)
                .await?
                .ok_or("EOF waiting for enemy loot")?;
            match frame.id {
                2 => return Err("disconnected waiting for enemy loot".into()),
                21 => {
                    if let Packet::DroppedItem(drop) = Packet::decode(&frame)?
                        && let Some(&(_, minimum, maximum)) =
                            rules.iter().find(|rule| rule.0 == drop.item)
                    {
                        if !(minimum..=maximum).contains(&drop.stack)
                            || drop.prefix != 0
                            || (drop.position[0] - npc.position[0]).abs() > 160.
                            || (drop.position[1] - npc.position[1]).abs() > 128.
                        {
                            return Err(
                                format!("invalid loot for NPC type {kind}: {drop:?}").into()
                            );
                        }
                        seen.insert(drop.item, drop);
                    }
                }
                23 => {
                    if let Packet::NpcSync(state) = Packet::decode(&frame)? {
                        defeated |= state.slot == npc.slot
                            && matches!(state.life, NpcLife::Byte(0) | NpcLife::Short(0));
                    }
                }
                _ => {}
            }
        }
        drops.extend(seen.into_values());
    }

    log.clear();
    let (mut late, _) = join(addr, password, &mut log).await?;
    for drop in &drops {
        if !log.iter().any(|packet| {
            matches!(packet, Packet::DroppedItem(other)
            if (other.slot, other.item, other.stack) == (drop.slot, drop.item, drop.stack))
        }) {
            return Err(format!("late entrant missed loot {drop:?}").into());
        }
    }
    let bricks = drops
        .iter()
        .find(|item| item.item == 662)
        .ok_or("missing Rainbow Bricks")?;
    if !log.iter().any(|packet| {
        matches!(packet, Packet::ItemOwner(owner)
        if owner.slot == bricks.slot && owner.player == player)
    }) {
        loop {
            if let Packet::ItemOwner(owner) = next(&mut collector, 22).await?
                && owner.slot == bricks.slot
                && owner.player == player
            {
                break;
            }
        }
    }
    let pickup = Packet::RemoveItem(bricks.slot);
    write_packet(&mut collector, &pickup).await?;
    observe(&mut hitter, &pickup).await?;
    observe(&mut late, &pickup).await?;

    write_packet(&mut collector, &Packet::RequestChest(LOOT_CHEST)).await?;
    let Packet::ChestState {
        chest, position, ..
    } = next(&mut collector, 33).await?
    else {
        return Err("missing opened loot chest".into());
    };
    if chest < 0 || position != LOOT_CHEST {
        return Err("server opened the wrong loot chest".into());
    }
    let deposit = Packet::ChestItem {
        chest,
        slot: 1,
        stack: bricks.stack,
        prefix: bricks.prefix,
        item: bricks.item,
    };
    write_packet(&mut collector, &deposit).await?;
    observe(&mut hitter, &deposit).await?;
    observe(&mut late, &deposit).await?;

    drop(late);
    log.clear();
    let (_later, _) = join(addr, password, &mut log).await?;
    if log
        .iter()
        .any(|packet| matches!(packet, Packet::DroppedItem(item) if item.item == 662))
    {
        return Err("new entrant still saw the collected Rainbow Bricks".into());
    }
    if !log.contains(&deposit) {
        return Err("new entrant missed the Rainbow Bricks in the loot chest".into());
    }
    println!(
        "Verified Blue Slime Gel, Rainbow Slime Gel and Rainbow Bricks, with pickup and chest storage by a second player."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{net::TcpListener, sync::oneshot, time::timeout};

    #[tokio::test]
    async fn players_share_and_pick_up_enemy_loot() -> Result<()> {
        let world = fixture()?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("npc-loot.wld");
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
        timeout(Duration::from_secs(8), run_loot(addr, None)).await??;
        stop.send(())
            .map_err(|_| "server stopped before shutdown")?;
        server.await??;
        let saved = World::load(path)?;
        assert!(saved.chests().iter().any(|chest| {
            chest.position == (i32::from(LOOT_CHEST[0]), i32::from(LOOT_CHEST[1]))
                && chest.items.iter().any(|item| {
                    item.slot == 1 && item.item_type == 662 && (30..=60).contains(&item.stack)
                })
        }));
        Ok(())
    }

    #[tokio::test]
    async fn players_share_knockback_and_save_the_landing_position() -> Result<()> {
        let world = fixture()?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("npc-motion.wld");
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
        timeout(Duration::from_secs(8), run_motion(addr, None, true)).await??;
        stop.send(())
            .map_err(|_| "server stopped before shutdown")?;
        server.await??;
        let saved = World::load(path)?;
        let blue = saved
            .npcs()
            .iter()
            .find(|npc| npc.kind == 1)
            .ok_or("missing saved Blue Slime")?;
        assert_eq!(blue.position[1], f32::from(LOWER) * 16. - 18.);
        assert!(saved.tile((LEFT + 1) as u32, FLOOR as u32)?.block.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn players_share_hits_and_defeated_saved_npcs_stay_removed() -> Result<()> {
        let world = fixture()?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("npc-combat.wld");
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
        let saved = World::load(path)?;
        assert_eq!(
            saved.npcs().iter().map(|npc| npc.kind).collect::<Vec<_>>(),
            [37, 22]
        );
        Ok(())
    }
}
