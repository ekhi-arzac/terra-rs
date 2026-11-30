//! Compare committed item positions after settling and after a terrain edit.
use super::{
    Result,
    entry::visible_tile,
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

struct DropCase {
    column: i16,
    block: u16,
    shape: u8,
    horizontal_offset: f32,
    item: i16,
    landing_offset: f32,
}

const HAMMERED_COLUMN: i16 = 2215;

// The horizontal offsets put opposite corners of the item box on the floor slopes.
const SHAPES: [DropCase; 7] = [
    DropCase {
        column: 2211,
        block: 1,
        shape: 1,
        horizontal_offset: 6.,
        item: 2,
        landing_offset: 8.,
    },
    DropCase {
        column: HAMMERED_COLUMN,
        block: 1,
        shape: 2,
        horizontal_offset: 6.,
        item: 3,
        landing_offset: 6.,
    },
    DropCase {
        column: 2219,
        block: 1,
        shape: 3,
        horizontal_offset: -6.,
        item: 9,
        landing_offset: 6.,
    },
    DropCase {
        column: 2223,
        block: 1,
        shape: 4,
        horizontal_offset: 6.,
        item: 8,
        landing_offset: 0.,
    },
    DropCase {
        column: 2227,
        block: 1,
        shape: 5,
        horizontal_offset: -6.,
        item: 26,
        landing_offset: 0.,
    },
    DropCase {
        column: 2231,
        block: 19,
        shape: 2,
        horizontal_offset: 6.,
        item: 30,
        landing_offset: 6.,
    },
    DropCase {
        column: 2235,
        block: 19,
        shape: 3,
        horizontal_offset: -6.,
        item: 11,
        landing_offset: 6.,
    },
];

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
    for DropCase {
        column,
        block,
        shape,
        ..
    } in SHAPES
    {
        for x in column - 1..=column + 1 {
            for y in DROP_ROW - 2..=LOWER_FLOOR {
                tiles.insert(
                    [x, y],
                    match y {
                        FIRST_FLOOR if x == column => Tile {
                            block: Some(block),
                            frame: (block == 19).then_some((if shape == 2 { 144 } else { 108 }, 0)),
                            flags: [0, shape << 4, 0, 0],
                            ..Tile::default()
                        },
                        LOWER_FLOOR => Tile {
                            block: Some(1),
                            ..Tile::default()
                        },
                        _ => Tile::default(),
                    },
                );
            }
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
    spawn_at(socket, position, item, velocity).await
}

pub(super) async fn spawn_at(
    socket: &mut TcpStream,
    position: [f32; 2],
    item: i16,
    velocity: [f32; 2],
) -> Result<DroppedItem> {
    spawn_item(
        socket,
        DroppedItem {
            slot: NEW_ITEM,
            position,
            velocity,
            stack: 1,
            prefix: 0,
            ownership: 1,
            item,
            shimmer: None,
            enemy_delay: None,
        },
    )
    .await
}

pub(super) async fn spawn_item(
    socket: &mut TcpStream,
    request: DroppedItem,
) -> Result<DroppedItem> {
    write_packet(socket, &Packet::DroppedItem(request)).await?;
    loop {
        if let Packet::DroppedItem(spawned) = next(socket, 21).await?
            && spawned.item == request.item
        {
            if spawned.position != request.position {
                return Err(format!("incorrect initial drop position {spawned:?}").into());
            }
            return Ok(spawned);
        }
    }
}

pub(super) async fn run_shaped(
    address: SocketAddr,
    password: Option<&str>,
    check_correction: bool,
) -> Result<()> {
    let (mut actor, _, _, _) = join(address, password).await?;
    let (mut observer, _, _, _) = join(address, password).await?;
    let mut expected = Vec::new();
    for case in SHAPES {
        let start = [
            f32::from(case.column) * 16. + case.horizontal_offset,
            f32::from(DROP_ROW) * 16.,
        ];
        let drop = spawn_at(&mut actor, start, case.item, [0.; 2]).await?;
        expected.push(DroppedItem {
            position: [
                start[0],
                f32::from(FIRST_FLOOR - 1) * 16. + case.landing_offset,
            ],
            ..drop
        });
    }
    sleep(Duration::from_millis(1200)).await;
    let mut log = Vec::new();
    let (_late, _, _, _) = join_capturing(address, password, &mut log).await?;
    check_settled(&log, &expected)?;

    let support = [HAMMERED_COLUMN, FIRST_FLOOR];
    write_packet(
        &mut actor,
        &Packet::TileChange {
            action: 23,
            position: support,
            value: 0,
            style: 0,
        },
    )
    .await?;
    let changed = &mut expected[1];
    changed.position[1] = f32::from(FIRST_FLOOR - 1) * 16. + 8.;
    if check_correction {
        observe(
            &mut observer,
            &Packet::ItemPosition {
                slot: changed.slot,
                position: changed.position,
            },
        )
        .await?;
    } else {
        sleep(Duration::from_millis(300)).await;
    }
    let mut after = Vec::new();
    let (_later, _, _, _) = join_capturing(address, password, &mut after).await?;
    if visible_tile(&after, support).map(|tile| tile.flags[1] & 0x70) != Some(0x10) {
        return Err("the later entrant missed the hammered half-block".into());
    }
    check_settled(&after, &expected)?;
    println!(
        "Verified settled drops on a half-block, four stone slopes and both stair directions, and resettling after hammering a support."
    );
    Ok(())
}

pub(super) fn check_settled(log: &[Packet], expected: &[DroppedItem]) -> Result<()> {
    let mut discrepancies = Vec::new();
    for expected in expected {
        let actual = log.iter().rev().find_map(|packet| match packet {
            Packet::DroppedItem(drop) if drop.slot == expected.slot => Some(drop),
            _ => None,
        });
        if actual.map(|drop| (drop.item, drop.position, drop.velocity))
            != Some((expected.item, expected.position, [0.; 2]))
        {
            discrepancies.push(format!(
                "expected item {} at {:?}, got {actual:?}",
                expected.item, expected.position
            ));
        }
    }
    if !discrepancies.is_empty() {
        return Err(discrepancies.join("\n").into());
    }
    Ok(())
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

    #[tokio::test]
    async fn shaped_supports_settle_drops_and_hammer_changes_persist() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("shaped.wld");
        let world = fixture()?;
        world.save(&path)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let (stop, end) = oneshot::channel();
        let server = tokio::spawn(terraria_network::serve_with_save(
            listener,
            4.try_into()?,
            String::new(),
            Some(world),
            Some(path.clone()),
            async {
                let _ = end.await;
            },
        ));
        timeout(Duration::from_secs(10), run_shaped(address, None, true)).await??;
        stop.send(())
            .map_err(|_| "server stopped before shutdown")?;
        server.await??;
        let support = World::load(&path)?.tile(HAMMERED_COLUMN as u32, FIRST_FLOOR as u32)?;
        assert_eq!((support.block, support.flags[1] & 0x70), (Some(1), 0x10));
        Ok(())
    }
}
