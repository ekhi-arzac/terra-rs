//! Check automatic terrain streaming using the compact entry fixture.
use super::{
    Result,
    entry::visible_tile,
    peers::{join, observe},
    resources::observe_edit,
};
use std::net::SocketAddr;
use terraria_network::{read_frame, write_packet};
use terraria_protocol::{
    Movement, NetworkText, Packet,
    section::{SECTION_HEIGHT, SECTION_WIDTH},
};
use tokio::net::TcpStream;

const REMOTE_TILE: [i16; 2] = [1100, 675];
const NEARBY_TILE: [i16; 2] = [1101, 675];

fn place_wall(position: [i16; 2]) -> Packet {
    Packet::TileChange {
        action: 3,
        position,
        value: 4,
        style: 0,
    }
}

fn movement(player: u8, [x, y]: [u16; 2]) -> Packet {
    Packet::Movement(Movement {
        player,
        flags: [72, 16, 0, 0],
        selected: 0,
        position: [
            f32::from(x * SECTION_WIDTH + SECTION_WIDTH / 2) * 16.,
            f32::from(y * SECTION_HEIGHT + SECTION_HEIGHT / 2) * 16.,
        ],
        velocity: None,
        mount: None,
        return_points: None,
        camera: None,
    })
}

async fn receive_sections(player: &mut TcpStream, expected: &[[u16; 2]]) -> Result<Vec<Packet>> {
    let mut packets = Vec::with_capacity(expected.len());
    let mut announced = false;
    while packets.len() < expected.len() {
        let frame = read_frame(player)
            .await?
            .ok_or("EOF awaiting movement sections")?;
        match frame.id {
            2 => {
                return Err(
                    format!("kicked during exploration: {:?}", Packet::decode(&frame)?).into(),
                );
            }
            9 => {
                let expected_status = Packet::Status {
                    count: expected.len() as i32,
                    text: NetworkText::key("LegacyInterface.44"),
                    flags: 0,
                };
                let status = Packet::decode(&frame)?;
                if announced || status != expected_status {
                    return Err(
                        format!("expected one status for {expected:?}, got {status:?}").into(),
                    );
                }
                announced = true;
            }
            10 => {
                let packet = Packet::decode(&frame)?;
                let Packet::TileSection(section) = &packet else {
                    return Err("invalid tile section response".into());
                };
                let [x, y] = expected[packets.len()];
                let origin = [
                    i32::from(x) * i32::from(SECTION_WIDTH),
                    i32::from(y) * i32::from(SECTION_HEIGHT),
                ];
                if !announced || section.origin != origin {
                    return Err(format!(
                        "expected section at {origin:?}, got {:?}",
                        section.origin
                    )
                    .into());
                }
                packets.push(packet);
            }
            _ => {}
        }
    }
    Ok(packets)
}

pub(super) async fn run(address: SocketAddr, password: Option<&str>) -> Result<()> {
    let (mut observer, other, _, _) = join(address, password).await?;
    let (mut explorer, player, _, _) = join(address, password).await?;
    let area = [
        [4, 3],
        [4, 4],
        [4, 5],
        [5, 3],
        [5, 4],
        [5, 5],
        [6, 3],
        [6, 4],
        [6, 5],
    ];

    let enter = movement(player, [5, 4]);
    write_packet(&mut explorer, &enter).await?;
    let first = receive_sections(&mut explorer, &area).await?;
    let before = visible_tile(&first, REMOTE_TILE).ok_or("missing remote fixture tile")?;
    if before.wall != 0 {
        return Err("exploration requires a fresh fixture world".into());
    }
    observe(&mut observer, &enter).await?;

    // A repeat in the same section leaves the next batch as just the new column.
    write_packet(&mut explorer, &enter).await?;
    let across = movement(player, [6, 4]);
    write_packet(&mut explorer, &across).await?;
    receive_sections(&mut explorer, &[[7, 3], [7, 4], [7, 5]]).await?;
    observe(&mut observer, &across).await?;

    write_packet(&mut explorer, &place_wall(REMOTE_TILE)).await?;
    write_packet(&mut explorer, &Packet::Ping).await?;
    observe(&mut explorer, &Packet::Ping).await?;

    let follow = movement(other, [5, 4]);
    write_packet(&mut observer, &follow).await?;
    let second = receive_sections(&mut observer, &area).await?;
    if visible_tile(&second, REMOTE_TILE).map(|tile| tile.wall) != Some(4) {
        return Err("the following player missed the remote wall edit".into());
    }
    let follow_up = place_wall(NEARBY_TILE);
    write_packet(&mut observer, &follow_up).await?;
    observe_edit(&mut explorer, &follow_up).await?;

    let edge = movement(player, [0, 0]);
    write_packet(&mut explorer, &edge).await?;
    receive_sections(&mut explorer, &[[0, 0], [0, 1], [1, 0], [1, 1]]).await?;
    observe(&mut observer, &edge).await?;
    println!(
        "Verified 9 movement sections, 3 new sections after crossing a boundary, a shared remote edit and 4 sections at the world edge."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use terraria_world::World;
    use tokio::{net::TcpListener, sync::oneshot, time::timeout};

    #[tokio::test]
    async fn movement_streams_sections_and_remote_edits_survive_a_save() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("exploration.wld");
        let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
        world.save(&path)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let (stop, shutdown) = oneshot::channel();
        let server = tokio::spawn(terraria_network::serve_with_save(
            listener,
            2.try_into()?,
            String::new(),
            Some(world),
            Some(path.clone()),
            async {
                let _ = shutdown.await;
            },
        ));
        timeout(Duration::from_secs(10), run(address, None)).await??;
        stop.send(()).unwrap();
        server.await??;
        let saved = World::load(path)?;
        for [x, y] in [REMOTE_TILE, NEARBY_TILE] {
            assert_eq!(saved.tile(x as u32, y as u32)?.wall, 4);
        }
        Ok(())
    }
}
