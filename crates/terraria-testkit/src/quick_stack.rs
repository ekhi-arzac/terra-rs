//! Verify shared quick-stack against a full stack, an occupied chest and a lock.
use super::{
    Result,
    peers::{join, join_capturing, observe},
    resources::next,
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};
use terraria_network::{read_frame, write_packet};
use terraria_protocol::{Equipment, Movement, Packet};
use terraria_world::{Chest, StoredItem, Tile, World};
use tokio::net::TcpStream;

const NEARBY: [i16; 2] = [2199, 232];
const LOCKED: [i16; 2] = [2205, 232];
const EMPTY: [i16; 2] = [2210, 232];
const FAR: [i16; 2] = [2225, 232];

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut cells = BTreeMap::new();
    let mut chests = BTreeMap::new();
    for (point, style, kind, stack) in [
        (NEARBY, 0, 3, 9996),
        (LOCKED, 4, 9, 11),
        (EMPTY, 0, 0, 0),
        (FAR, 0, 3, 10),
    ] {
        for dx in 0..2 {
            for dy in 0..2 {
                cells.insert(
                    [point[0] + dx, point[1] + dy],
                    Tile {
                        block: Some(21),
                        frame: Some((style * 36 + dx * 18, dy * 18)),
                        ..Tile::default()
                    },
                );
            }
            cells.insert(
                [point[0] + dx, point[1] + 2],
                Tile {
                    block: Some(1),
                    ..Tile::default()
                },
            );
        }
        let [x, y] = point.map(i32::from);
        let items = (stack != 0).then_some(StoredItem {
            slot: 0,
            stack,
            prefix: 0,
            item_type: kind,
        });
        chests.insert(
            (x, y),
            Some(Chest {
                position: (x, y),
                name: format!("Storage {x}"),
                capacity: 40,
                items: items.into_iter().collect(),
            }),
        );
    }
    Ok(world.with_containers(&cells, &chests)?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "quick-stack.wld")
}

fn item(player: u8, slot: i16, item: i16, stack: i16, flags: u8) -> Packet {
    Packet::Equipment(Equipment {
        player,
        slot,
        item,
        stack,
        prefix: 0,
        flags,
    })
}

pub(super) fn chest_slot(chest: i16, slot: u8, item: i16, stack: i16) -> Packet {
    Packet::ChestItem {
        chest,
        slot,
        item,
        stack,
        prefix: 0,
    }
}

pub(super) fn chest_id(log: &[Packet], position: [i16; 2]) -> Result<i16> {
    log.iter()
        .find_map(|packet| match packet {
            Packet::TileSection(section) => section
                .chests
                .iter()
                .find(|object| object.position == position)
                .map(|object| object.index),
            _ => None,
        })
        .ok_or_else(|| format!("missing chest at {position:?}").into())
}

pub(super) async fn expect_batch(
    socket: &mut TcpStream,
    expected: impl IntoIterator<Item = Packet>,
) -> Result<()> {
    let mut outstanding: Vec<_> = expected.into_iter().collect();
    while !outstanding.is_empty() {
        let frame = read_frame(socket).await?.ok_or("EOF during quick-stack")?;
        if frame.id == 2 {
            return Err(format!("disconnected waiting for {outstanding:?}").into());
        }
        if outstanding.iter().any(|packet| packet.id() == frame.id) {
            let value = Packet::decode(&frame)?;
            if let Some(index) = outstanding.iter().position(|packet| *packet == value) {
                outstanding.swap_remove(index);
            }
        }
    }
    Ok(())
}

pub(super) async fn run(address: SocketAddr, password: Option<&str>) -> Result<()> {
    let mut log = Vec::new();
    let (mut player, first, _, _) = join_capturing(address, password, &mut log).await?;
    let (mut peer, second, _, _) = join(address, password).await?;
    let nearby = chest_id(&log, NEARBY)?;
    let locked = chest_id(&log, LOCKED)?;
    let empty = chest_id(&log, EMPTY)?;
    let far = chest_id(&log, FAR)?;
    let mut both_blocked = vec![nearby as u16, locked as u16];
    both_blocked.sort_unstable();
    for (socket, number) in [(&mut player, first), (&mut peer, second)] {
        approach(socket, number).await?;
    }
    for upload in [
        item(first, 10, 3, 17, 0),
        item(first, 11, 2, 4, 0),
        item(first, 12, 9, 5, 0),
    ] {
        write_packet(&mut player, &upload).await?;
    }
    write_packet(&mut peer, &item(second, 10, 3, 19, 0)).await?;
    write_packet(&mut peer, &Packet::RequestChest(NEARBY)).await?;
    if !matches!(next(&mut peer, 33).await?, Packet::ChestState { chest, .. } if chest == nearby) {
        return Err("second player could not open the nearby chest".into());
    }

    let quick = Packet::QuickStack {
        slots: vec![10, 11, 12],
        by_category: false,
    };
    write_packet(&mut player, &quick).await?;
    expect_batch(
        &mut player,
        [
            Packet::QuickStackBlocked(both_blocked),
            item(first, 10, 3, 17, 2),
            item(first, 11, 2, 4, 0),
            item(first, 12, 9, 5, 2),
        ],
    )
    .await?;
    write_packet(
        &mut peer,
        &Packet::ChestState {
            chest: -1,
            position: [0; 2],
            name: None,
        },
    )
    .await?;
    observe(
        &mut player,
        &Packet::PlayerChest {
            player: second,
            chest: -1,
        },
    )
    .await?;

    let other = Packet::QuickStack {
        slots: vec![10],
        by_category: true,
    };
    tokio::try_join!(
        write_packet(&mut player, &quick),
        write_packet(&mut peer, &other)
    )?;
    for (socket, id) in [(&mut player, first), (&mut peer, second)] {
        expect_batch(
            socket,
            [
                item(id, 10, 0, 0, 0),
                chest_slot(nearby, 0, 3, 9999),
                chest_slot(nearby, 1, 3, 33),
            ],
        )
        .await?;
    }
    // A repeated action sees an empty source slot and cannot deposit a second copy.
    write_packet(&mut player, &quick).await?;
    observe(&mut player, &item(first, 10, 0, 0, 0)).await?;

    log.clear();
    let (_late, _, _, _) = join_capturing(address, password, &mut log).await?;
    for expected in [
        chest_slot(nearby, 0, 3, 9999),
        chest_slot(nearby, 1, 3, 33),
        chest_slot(locked, 0, 9, 11),
        chest_slot(empty, 0, 0, 0),
        chest_slot(far, 0, 3, 10),
    ] {
        if !log.contains(&expected) {
            return Err(format!("late join missed {expected:?}").into());
        }
    }
    println!(
        "Quick-stack respected the lock, other player's open chest, range and stack cap. Two transfers conserved all 36 stone."
    );
    Ok(())
}

pub(super) async fn approach(socket: &mut TcpStream, player: u8) -> Result<()> {
    write_packet(
        socket,
        &Packet::Movement(Movement {
            player,
            flags: [0; 4],
            selected: 0,
            position: [2186. * 16., 232. * 16.],
            velocity: None,
            mount: None,
            return_points: None,
            camera: None,
        }),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        net::TcpListener,
        sync::oneshot,
        time::{Duration, timeout},
    };

    #[tokio::test]
    async fn simultaneous_quick_stack_conserves_items_and_survives_save() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("quick-stack.wld");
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
        timeout(Duration::from_secs(10), async {
            run(address, None).await?;
            let mut log = Vec::new();
            let (mut socket, player, _, _) = join_capturing(address, None, &mut log).await?;
            let nearby = chest_id(&log, NEARBY)?;
            approach(&mut socket, player).await?;
            let favorite = item(player, 10, 3, 5, 1);
            let coins = item(player, 11, 71, 9, 0);
            for upload in [favorite.clone(), coins.clone(), item(player, 12, 3, 6, 0)] {
                write_packet(&mut socket, &upload).await?;
            }
            write_packet(
                &mut socket,
                &Packet::QuickStack {
                    slots: vec![10, 11, 12, 12],
                    by_category: false,
                },
            )
            .await?;
            expect_batch(
                &mut socket,
                [
                    favorite,
                    coins,
                    item(player, 12, 0, 0, 0),
                    chest_slot(nearby, 1, 3, 39),
                ],
            )
            .await
        })
        .await??;
        stop.send(()).map_err(|_| "server stopped before saving")?;
        server.await??;
        let saved = World::load(path)?;
        let chest = saved
            .chests()
            .iter()
            .find(|c| c.position == (2199, 232))
            .ok_or("missing saved chest")?;
        let stacks: Vec<_> = chest
            .items
            .iter()
            .map(|item| (item.item_type, item.stack))
            .collect();
        assert_eq!(stacks, [(3, 9999), (3, 39)]);
        Ok(())
    }
}
