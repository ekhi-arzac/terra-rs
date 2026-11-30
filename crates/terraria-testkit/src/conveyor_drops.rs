//! Check ground stacks on a flat conveyor circuit.
use super::{
    Result,
    construction::{recover_block, send_edit},
    drop_motion::{check_settled, spawn_at},
    entry::visible_tile,
    peers::{join, join_capturing, observe},
    resources::next,
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path, time::Duration};
use terraria_network::write_packet;
use terraria_protocol::{DroppedItem, Packet};
use terraria_world::{Tile, World};

const FLOOR: i16 = 230;
const WIDTH: i16 = 18;
const BUILD_CELLS: [([i16; 2], u16, i16); 2] = [
    ([2065, FLOOR - 1], 421, 3609),
    ([2067, FLOOR - 1], 422, 3610),
];

struct Lane {
    left: i16,
    block: u16,
    item: i16,
    direction: i16,
    half_block: bool,
}

const LANES: [Lane; 4] = [
    Lane {
        left: 2040,
        block: 421,
        item: 3,
        direction: 1,
        half_block: false,
    },
    Lane {
        left: 2080,
        block: 422,
        item: 9,
        direction: -1,
        half_block: false,
    },
    Lane {
        left: 2120,
        block: 421,
        item: 2,
        direction: 0,
        half_block: false,
    },
    Lane {
        left: 2160,
        block: 421,
        item: 8,
        direction: 1,
        half_block: true,
    },
];

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut edits = BTreeMap::new();
    for lane in LANES {
        for x in lane.left - 1..=lane.left + WIDTH {
            for y in FLOOR - 5..=FLOOR + 2 {
                let wall = x == lane.left - 1 || x == lane.left + WIDTH;
                let block = if wall || y == FLOOR + 2 {
                    Some(1)
                } else {
                    (y == FLOOR).then_some(lane.block)
                };
                let inactive = y == FLOOR && !wall && lane.direction == 0;
                let half_block = y == FLOOR && !wall && lane.half_block;
                edits.insert(
                    [x, y],
                    Tile {
                        block,
                        flags: [
                            0,
                            if half_block { 0x10 } else { 0 },
                            if inactive { 6 } else { 0 },
                            0,
                        ],
                        ..Tile::default()
                    },
                );
            }
        }
    }
    for (position, _, _) in BUILD_CELLS {
        let [x, y] = position;
        edits.insert([x, y - 1], Tile::default());
        edits.insert(position, Tile::default());
        edits.insert(
            [x, y + 1],
            Tile {
                block: Some(1),
                ..Tile::default()
            },
        );
    }
    Ok(world.with_edits(&edits, &BTreeMap::new())?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "conveyor.wld")
}

pub(super) async fn run(
    address: SocketAddr,
    password: Option<&str>,
    check_corrections: bool,
) -> Result<()> {
    let (mut owner, _, _, _) = join(address, password).await?;
    let (mut observer, _, _, _) = join(address, password).await?;
    let mut expected = Vec::new();
    for lane in LANES {
        let center = lane.left + WIDTH / 2;
        let half_height = if lane.half_block { 8. } else { 0. };
        let start = [
            f32::from(center) * 16.,
            f32::from(FLOOR - 1) * 16. + half_height,
        ];
        let item = spawn_at(&mut owner, start, lane.item, [0.; 2]).await?;
        observe(&mut observer, &Packet::DroppedItem(item)).await?;
        let end = match lane.direction {
            1 => [lane.left + WIDTH - 1, FLOOR - 1],
            -1 => [lane.left, FLOOR - 1],
            _ => [center, FLOOR + 1],
        };
        expected.push(DroppedItem {
            position: [
                f32::from(end[0]) * 16.,
                f32::from(end[1]) * 16. + half_height,
            ],
            ..item
        });
    }
    tokio::time::sleep(Duration::from_millis(1700)).await;
    let mut snapshot = Vec::new();
    let (mut late, _, _, _) = join_capturing(address, password, &mut snapshot).await?;
    check_settled(&snapshot, &expected)?;
    if check_corrections {
        let mut pending: BTreeMap<_, _> = expected.iter().map(|i| (i.slot, i.position)).collect();
        while !pending.is_empty() {
            if let Packet::ItemPosition { slot, position } = next(&mut observer, 160).await?
                && pending.get(&slot) == Some(&position)
            {
                pending.remove(&slot);
            }
        }
    }
    let pickup = Packet::RemoveItem(expected[0].slot);
    write_packet(&mut owner, &pickup).await?;
    observe(&mut observer, &pickup).await?;
    observe(&mut late, &pickup).await?;
    drop(late);
    for (position, block, item) in BUILD_CELLS {
        send_edit(
            &mut owner,
            &mut observer,
            1,
            position,
            block as i16,
            |tile| tile.block == Some(block),
        )
        .await?;
        recover_block(&mut owner, &mut observer, position, item).await?;
        send_edit(
            &mut owner,
            &mut observer,
            1,
            position,
            block as i16,
            |tile| tile.block == Some(block),
        )
        .await?;
    }
    snapshot.clear();
    let (_late, _, _, _) = join_capturing(address, password, &mut snapshot).await?;
    for (position, block, _) in BUILD_CELLS {
        if visible_tile(&snapshot, position).and_then(|tile| tile.block) != Some(block) {
            return Err(format!("late entrant did not see belt {block} at {position:?}").into());
        }
    }
    println!(
        "Verified belt placement and recovery, both directions, half-block transport, inactive belts and pickup."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{net::TcpListener, sync::oneshot, time::timeout};

    #[tokio::test]
    async fn players_share_conveyed_ground_items() -> Result<()> {
        let world = fixture()?;
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("conveyor.wld");
        world.save(&path)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let (stop, closed) = oneshot::channel();
        let server = tokio::spawn(terraria_network::serve_with_save(
            listener,
            3.try_into()?,
            String::new(),
            Some(world),
            Some(path.clone()),
            async {
                let _ = closed.await;
            },
        ));
        timeout(Duration::from_secs(8), run(address, None, true)).await??;
        stop.send(())
            .map_err(|_| "server stopped before shutdown")?;
        server.await??;
        let saved = World::load(path)?;
        for ([x, y], block, _) in BUILD_CELLS {
            assert_eq!(saved.tile(x as u32, y as u32)?.block, Some(block));
        }
        Ok(())
    }
}
