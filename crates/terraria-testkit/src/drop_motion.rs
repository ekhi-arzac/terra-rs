//! Compare committed item positions after settling and after a terrain edit.
use super::{
    Result,
    peers::{join, join_capturing, observe},
    resources::next,
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path, time::Duration};
use terraria_network::write_packet;
use terraria_protocol::{DroppedItem, NEW_ITEM, Packet};
use terraria_world::{Tile, World};
use tokio::{net::TcpStream, time::sleep};

const COLUMN: i16 = 2199;
const FIRST_FLOOR: i16 = 222;
const LOWER_FLOOR: i16 = 228;
const DROP_ROW: i16 = 216;
const WALL_COLUMN: i16 = COLUMN + 7;

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut tiles = BTreeMap::new();
    for x in COLUMN - 1..=COLUMN + 2 {
        for y in DROP_ROW - 2..=LOWER_FLOOR {
            let tile = match y {
                LOWER_FLOOR => Tile {
                    block: Some(19),
                    frame: Some((0, 0)),
                    ..Tile::default()
                },
                FIRST_FLOOR if x == COLUMN => Tile {
                    block: Some(1),
                    ..Tile::default()
                },
                _ => Tile::default(),
            };
            tiles.insert([x, y], tile);
        }
    }
    for x in WALL_COLUMN - 3..=WALL_COLUMN {
        for y in DROP_ROW - 2..=FIRST_FLOOR {
            let tile = Tile {
                block: (x == WALL_COLUMN || y == FIRST_FLOOR).then_some(1),
                ..Tile::default()
            };
            tiles.insert([x, y], tile);
        }
    }
    Ok(world.with_edits(&tiles, &Default::default())?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "drops.wld")
}

async fn spawn(
    socket: &mut TcpStream,
    column: i16,
    item: i16,
    velocity: [f32; 2],
) -> Result<DroppedItem> {
    let position = [column, DROP_ROW].map(|n| f32::from(n) * 16.);
    write_packet(
        socket,
        &Packet::DroppedItem(DroppedItem {
            slot: NEW_ITEM,
            position,
            velocity,
            stack: 1,
            prefix: 0,
            ownership: 1,
            item,
            shimmer: None,
            enemy_delay: None,
        }),
    )
    .await?;
    loop {
        if let Packet::DroppedItem(spawned) = next(socket, 21).await?
            && spawned.item == item
        {
            if spawned.position != position {
                return Err(format!("incorrect initial drop position {spawned:?}").into());
            }
            return Ok(spawned);
        }
    }
}

pub(super) async fn run(
    address: SocketAddr,
    password: Option<&str>,
    check_corrections: bool,
) -> Result<()> {
    let (mut actor, _, _, _) = join(address, password).await?;
    let (mut observer, _, _, _) = join(address, password).await?;
    let falling = spawn(&mut actor, COLUMN, 2, [0.; 2]).await?;
    let floating = spawn(&mut actor, COLUMN + 1, 520, [0.; 2]).await?;
    let thrown = spawn(&mut actor, WALL_COLUMN - 3, 9, [4., 0.]).await?;
    for floor in [FIRST_FLOOR, LOWER_FLOOR] {
        if floor == LOWER_FLOOR {
            write_packet(
                &mut actor,
                &Packet::TileChange {
                    action: 0,
                    position: [COLUMN, FIRST_FLOOR],
                    value: 0,
                    style: 0,
                },
            )
            .await?;
        }
        let position = [COLUMN, floor - 1].map(|n| f32::from(n) * 16.);
        if check_corrections {
            observe(
                &mut observer,
                &Packet::ItemPosition {
                    slot: falling.slot,
                    position,
                },
            )
            .await?;
        } else {
            // The reference has no explicit landing acknowledgement. Allow the drop to settle.
            sleep(Duration::from_millis(1200)).await;
        }
        let mut log = Vec::new();
        let (_late, _, _, _) = join_capturing(address, password, &mut log).await?;
        let expected = DroppedItem {
            position,
            velocity: [0.; 2],
            ..falling
        };
        let stopped = DroppedItem {
            position: [WALL_COLUMN - 1, FIRST_FLOOR - 1].map(|n| f32::from(n) * 16.),
            velocity: [0.; 2],
            ..thrown
        };
        for expected in [expected, floating, stopped] {
            let actual = log.iter().rev().find_map(|p| match p {
                Packet::DroppedItem(item) if item.slot == expected.slot => Some(*item),
                _ => None,
            });
            if actual.map(|item| (item.item, item.position, item.velocity))
                != Some((expected.item, expected.position, expected.velocity))
            {
                return Err(format!(
                    "expected item {} at {:?} with zero velocity, got {actual:?}",
                    expected.item, expected.position
                )
                .into());
            }
        }
    }
    let pickup = Packet::RemoveItem(falling.slot);
    write_packet(&mut actor, &pickup).await?;
    observe(&mut observer, &pickup).await?;
    println!(
        "A drop settled on stone, fell to a platform when its support was mined, and could still be picked up."
    );
    println!(
        "Late joins also verified a thrown drop stopping at a wall and a floating drop holding its position."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{net::TcpListener, sync::oneshot, time::timeout};

    #[tokio::test]
    async fn settled_items_wake_after_their_support_is_mined() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let (stop, end) = oneshot::channel();
        let server = tokio::spawn(terraria_network::serve(
            listener,
            4.try_into()?,
            String::new(),
            Some(fixture()?),
            async {
                let _ = end.await;
            },
        ));
        timeout(Duration::from_secs(10), run(address, None, true)).await??;
        stop.send(())
            .map_err(|_| "server stopped before shutdown")?;
        server.await??;
        Ok(())
    }
}
