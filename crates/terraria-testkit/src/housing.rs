//! Interoperate with the client housing requests and observe changes after terrain edits.
use super::{
    Result,
    construction::send_edit,
    entry::NpcCapture,
    peers::{join_with_npcs, observe},
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};
use terraria_network::{read_frame, write_packet};
use terraria_protocol::{Packet, Vitals};
use terraria_world::{Tile, World};
use tokio::net::TcpStream;

const LEFT: i16 = 2110;
const TOP: i16 = 222;
const RIGHT: i16 = LEFT + 11;
const FLOOR: i16 = TOP + 7;
const QUERY: [i16; 2] = [LEFT + 5, TOP + 3];
const BREACH: [i16; 2] = [RIGHT, TOP + 3];
const HOME: [i16; 2] = [LEFT + 6, FLOOR];

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut tiles = BTreeMap::new();
    for x in 2075..=2125 {
        tiles.insert(
            [x, 234],
            Tile {
                block: Some(1),
                ..Tile::default()
            },
        );
    }
    for x in LEFT - 2..=RIGHT + 2 {
        for y in TOP - 2..=FLOOR + 2 {
            let inside = (LEFT + 1..RIGHT).contains(&x) && (TOP + 1..FLOOR).contains(&y);
            let mut tile = Tile::default();
            if inside {
                tile.wall = 4;
            } else if (LEFT..=RIGHT).contains(&x) && (TOP..=FLOOR).contains(&y) {
                tile.block = Some(30);
            }
            if x == LEFT && (FLOOR - 3..FLOOR).contains(&y) {
                tile.block = Some(10);
                tile.frame = Some((0, (y - FLOOR + 3) * 18));
            }
            if x == LEFT + 7 && (FLOOR - 2..FLOOR).contains(&y) {
                tile.block = Some(15);
                tile.frame = Some((0, (y - FLOOR + 2) * 18));
            }
            if (LEFT + 8..=LEFT + 9).contains(&x) && y == FLOOR - 1 {
                tile.block = Some(18);
                tile.frame = Some(((x - LEFT - 8) * 18, 0));
            }
            if [x, y] == [LEFT + 4, TOP + 2] {
                tile.block = Some(4);
                tile.frame = Some((22, 0));
            }
            tiles.insert([x, y], tile);
        }
    }
    Ok(world.with_edits(&tiles, &BTreeMap::new())?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "housing.wld")
}

pub(super) fn check_save(path: &Path, homeless: bool) -> Result<()> {
    let world = World::load(path)?;
    let guide = world
        .npcs()
        .iter()
        .find(|npc| npc.kind == 22)
        .and_then(|npc| npc.town.as_ref())
        .ok_or("missing saved Guide")?;
    let expected_home = HOME.map(i32::from);
    if guide.home != expected_home
        || guide.homeless != homeless
        || !world
            .town_room_assignments()?
            .contains(&(22, expected_home))
        || world
            .tile(BREACH[0] as u32, BREACH[1] as u32)?
            .block
            .is_none()
            != homeless
    {
        return Err(format!("unexpected saved Guide housing {guide:?}").into());
    }
    Ok(())
}

async fn join(addr: SocketAddr, password: Option<&str>) -> Result<(TcpStream, u8, Packet)> {
    let mut log = Vec::new();
    let (socket, player, _, _) =
        join_with_npcs(addr, password, &mut log, None, NpcCapture::Town).await?;
    let slot = log
        .iter()
        .find_map(|packet| match packet {
            Packet::NpcSync(npc) if npc.kind == 22 => Some(i16::from(npc.slot)),
            _ => None,
        })
        .ok_or("missing Guide")?;
    let home = log
        .into_iter()
        .rev()
        .find(|packet| matches!(packet, Packet::NpcHome { slot: id, .. } if *id == slot))
        .ok_or("missing Guide housing state")?;
    Ok((socket, player, home))
}

async fn next_home(socket: &mut TcpStream, id: i16, expected: u8) -> Result<Packet> {
    loop {
        let frame = read_frame(socket).await?.ok_or("EOF watching housing")?;
        if frame.id == 2 {
            return Err("server disconnected a housing observer".into());
        }
        if frame.id == 60 {
            let packet = Packet::decode(&frame)?;
            if matches!(packet, Packet::NpcHome { slot, state, .. } if slot == id && state == expected)
            {
                return Ok(packet);
            }
        }
    }
}

async fn assign(addr: SocketAddr, password: Option<&str>) -> Result<(TcpStream, TcpStream, i16)> {
    let (mut owner, player, first) = join(addr, password).await?;
    let (mut observer, _, _) = join(addr, password).await?;
    let Packet::NpcHome { slot: id, .. } = first else {
        unreachable!()
    };
    println!("Guide on entry {first:?}");
    write_packet(
        &mut owner,
        &Packet::NpcHome {
            slot: id,
            position: QUERY,
            state: 0,
        },
    )
    .await?;
    let marker = Packet::Life(Vitals {
        player,
        current: 99,
        maximum: 100,
    });
    write_packet(&mut owner, &marker).await?;
    observe(&mut observer, &marker).await?;
    let assigned = Packet::NpcHome {
        slot: id,
        position: HOME,
        state: 2,
    };
    let (late, _, joined) = join(addr, password).await?;
    if joined != assigned {
        return Err(format!("late entrant saw {joined:?}, expected {assigned:?}").into());
    }
    drop(late);
    println!("Guide assigned {joined:?}");
    Ok((owner, observer, id))
}

async fn open_wall(
    addr: SocketAddr,
    password: Option<&str>,
    owner: &mut TcpStream,
    observer: &mut TcpStream,
    id: i16,
) -> Result<()> {
    send_edit(owner, observer, 4, BREACH, 0, |tile| tile.block.is_none()).await?;
    let invalidated = next_home(observer, id, 1).await?;
    println!("Guide invalidated {invalidated:?}");
    let (_late, _, joined) = join(addr, password).await?;
    if joined != invalidated {
        return Err(format!("late entrant saw {joined:?}, expected {invalidated:?}").into());
    }
    Ok(())
}

pub(super) async fn run(addr: SocketAddr, password: Option<&str>) -> Result<()> {
    let (mut owner, mut observer, id) = assign(addr, password).await?;
    open_wall(addr, password, &mut owner, &mut observer, id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use terraria_network::{Administration, ConsoleCommand};
    use tokio::{
        net::TcpListener,
        sync::mpsc,
        time::{sleep, timeout},
    };

    #[tokio::test]
    async fn home_assignment_and_terrain_invalidation_survive_checkpoints() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("housing.wld");
        let world = fixture()?;
        let initial_revision = world.metadata().revision;
        world.save(&path)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let (admin, commands) = mpsc::channel(2);
        let server = tokio::spawn(terraria_network::serve_managed(
            listener,
            5.try_into()?,
            String::new(),
            Some(world),
            Some(path.clone()),
            Administration {
                commands,
                autosave_seconds: None,
            },
            std::future::pending(),
        ));
        let (mut owner, mut observer, id) =
            timeout(Duration::from_secs(8), assign(addr, None)).await??;
        admin.send(ConsoleCommand::Save).await?;
        timeout(Duration::from_secs(3), async {
            while World::load(&path)?.metadata().revision == initial_revision {
                sleep(Duration::from_millis(10)).await;
            }
            check_save(&path, false)
        })
        .await??;
        timeout(
            Duration::from_secs(8),
            open_wall(addr, None, &mut owner, &mut observer, id),
        )
        .await??;
        admin.send(ConsoleCommand::Exit).await?;
        server.await??;
        check_save(&path, true)
    }
}
