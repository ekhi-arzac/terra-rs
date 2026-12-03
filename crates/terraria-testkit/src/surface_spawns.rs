//! Observe naturally spawned surface slimes with several connected players.
use super::{
    Result,
    entry::NpcCapture,
    peers::{join_with_npcs, observe},
    resources::next,
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};
use terraria_network::write_packet;
use terraria_protocol::{Movement, NpcLife, NpcStrike, NpcSync, Packet};
use terraria_world::{Tile, World};
use tokio::net::TcpStream;

const CENTER: i16 = 1880;
const FLOOR: i16 = 234;

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let ground = (CENTER - 92..=CENTER + 92)
        .flat_map(|x| {
            (FLOOR..=FLOOR + 3).map(move |y| {
                (
                    [x, y],
                    Tile {
                        block: Some(if y == FLOOR { 2 } else { 0 }),
                        ..Tile::default()
                    },
                )
            })
        })
        .collect();
    Ok(world.with_edits(&ground, &BTreeMap::new())?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "surface-spawns.wld")
}

async fn join(
    addr: SocketAddr,
    password: Option<&str>,
    capture: &mut Vec<Packet>,
) -> Result<(TcpStream, u8)> {
    let (socket, player, _, _) =
        join_with_npcs(addr, password, capture, None, NpcCapture::All).await?;
    Ok((socket, player))
}

fn at_clearing(player: u8) -> Packet {
    movement(
        player,
        [f32::from(CENTER) * 16. - 2., f32::from(FLOOR) * 16. - 42.],
    )
}

fn movement(player: u8, position: [f32; 2]) -> Packet {
    Packet::Movement(Movement {
        player,
        flags: [64, 16, 0, 0],
        selected: 0,
        position,
        velocity: None,
        mount: None,
        return_points: None,
        camera: None,
    })
}

fn is_day_slime(npc: NpcSync) -> bool {
    matches!(npc.kind, -3 | 1)
        && npc.life == NpcLife::Full
        && (1000. ..=1380.).contains(&(npc.position[0] - f32::from(CENTER) * 16.).abs())
        && (f32::from(FLOOR) * 16. - 60. ..=f32::from(FLOOR) * 16.).contains(&npc.position[1])
}

pub(super) async fn run(addr: SocketAddr, password: Option<&str>) -> Result<()> {
    let (mut hitter, first) = join(addr, password, &mut Vec::new()).await?;
    let (mut observer, second) = join(addr, password, &mut Vec::new()).await?;
    write_packet(&mut hitter, &at_clearing(first)).await?;
    observe(&mut observer, &at_clearing(first)).await?;
    write_packet(&mut observer, &at_clearing(second)).await?;
    // Both clients moved to the clearing. The first qualifying spawn can be on either side.
    let spawned = loop {
        if let Packet::NpcSync(npc) = next(&mut observer, 23).await?
            && is_day_slime(npc)
        {
            break npc;
        }
    };
    let same = |other: NpcSync| {
        (other.slot, other.generation, other.kind)
            == (spawned.slot, spawned.generation, spawned.kind)
    };
    loop {
        if let Packet::NpcSync(npc) = next(&mut hitter, 23).await?
            && same(npc)
        {
            break;
        }
    }

    let mut capture = Vec::new();
    let (mut late, _) = join(addr, password, &mut capture).await?;
    if !capture
        .iter()
        .any(|packet| matches!(packet, Packet::NpcSync(npc) if same(*npc)))
    {
        return Err(format!("late entrant missed the spawned slime {spawned:?}").into());
    }
    let approach = movement(
        first,
        [spawned.position[0] - 30., spawned.position[1] - 16.],
    );
    write_packet(&mut hitter, &approach).await?;
    observe(&mut late, &approach).await?;
    let hit = NpcStrike {
        slot: spawned.slot,
        generation: spawned.generation,
        damage: 45,
        knockback: 0.,
        direction: 1,
        critical: false,
    };
    write_packet(&mut hitter, &Packet::NpcStrike(hit)).await?;
    observe(&mut hitter, &Packet::NpcDamageAck).await?;
    for socket in [&mut observer, &mut late] {
        let mut defeated = false;
        let mut gel = false;
        while !defeated || !gel {
            let frame = terraria_network::read_frame(socket)
                .await?
                .ok_or("EOF watching the fight")?;
            match frame.id {
                2 => return Err("server disconnected a combat observer".into()),
                21 => {
                    gel |= matches!(Packet::decode(&frame)?, Packet::DroppedItem(item)
                    if item.item == 23 && (1..=2).contains(&item.stack))
                }
                23 => {
                    defeated |= matches!(Packet::decode(&frame)?, Packet::NpcSync(npc)
                    if same(npc) && npc.life == NpcLife::Byte(0))
                }
                _ => {}
            }
        }
    }
    println!(
        "Verified a naturally spawned surface slime, a matching late-join snapshot, shared combat and Gel."
    );
    Ok(())
}
