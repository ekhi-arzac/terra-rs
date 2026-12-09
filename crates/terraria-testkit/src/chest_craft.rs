//! Verify remote ingredient consumption against two identical worlds.
use super::{
    Result,
    peers::{join, join_capturing, observe},
    quick_stack::{approach, chest_id, chest_slot, expect_batch},
    resources::next,
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};
use terraria_network::{read_frame, write_packet};
use terraria_protocol::{CRAFT_MODULE, ChestCraft, CraftIngredient, Packet};
use terraria_world::{Chest, StoredItem, Tile, World};
use tokio::net::TcpStream;

const LEFT: [i16; 2] = [2184, 232];
const RIGHT: [i16; 2] = [2200, 232];
const LOCKED: [i16; 2] = [2205, 232];
const WOOD_GROUP: i32 = 1_000_025;
const IRON_GROUP: i32 = 1_000_028;

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut tiles = BTreeMap::new();
    let mut chests = BTreeMap::new();
    for (pos @ [x, y], style, items) in [
        (LEFT, 0, &[(9, 4), (3, 12), (704, 3)][..]),
        (RIGHT, 0, &[(2503, 8), (22, 2), (9, 4)]),
        (LOCKED, 4, &[(9, 12)]),
    ] {
        for dx in 0..2 {
            for dy in 0..2 {
                tiles.insert(
                    [x + dx, y + dy],
                    Tile {
                        block: Some(21),
                        frame: Some((style * 36 + dx * 18, dy * 18)),
                        ..Tile::default()
                    },
                );
            }
            tiles.insert(
                [x + dx, y + 2],
                Tile {
                    block: Some(1),
                    ..Tile::default()
                },
            );
        }
        let (x, y) = (i32::from(pos[0]), i32::from(pos[1]));
        chests.insert(
            (x, y),
            Some(Chest {
                position: (x, y),
                name: format!("Craft {x}"),
                capacity: 40,
                items: items
                    .iter()
                    .enumerate()
                    .map(|(slot, &(item_type, stack))| StoredItem {
                        slot: slot as u32,
                        stack,
                        prefix: 0,
                        item_type,
                    })
                    .collect(),
            }),
        );
    }
    Ok(world.with_containers(&tiles, &chests)?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "chest-craft.wld")
}

fn request(chests: &[i16], ingredients: &[(i32, i32)]) -> Packet {
    Packet::ChestCraft(ChestCraft {
        ingredients: ingredients
            .iter()
            .map(|&(item_or_group, amount)| CraftIngredient {
                item_or_group,
                amount,
            })
            .collect(),
        chests: chests.iter().copied().map(i32::from).collect(),
    })
}

async fn reply(socket: &mut TcpStream) -> Result<bool> {
    while let Some(frame) = read_frame(socket).await? {
        if frame.id == 2 {
            return Err("server disconnected a crafting player".into());
        }
        if frame.id == 82
            && frame.payload.starts_with(&CRAFT_MODULE.to_le_bytes())
            && let Packet::ChestCraftResult(approved) = Packet::decode(&frame)?
        {
            return Ok(approved);
        }
    }
    Err("EOF waiting for a crafting result".into())
}

fn final_slots(a: i16, b: i16, c: i16) -> [Packet; 7] {
    [
        chest_slot(a, 0, 9, 4),
        chest_slot(a, 1, 3, 4),
        chest_slot(a, 2, 704, 2),
        chest_slot(b, 0, 0, 0),
        chest_slot(b, 1, 0, 0),
        chest_slot(b, 2, 9, 2),
        chest_slot(c, 0, 9, 12),
    ]
}

pub(super) async fn run(addr: SocketAddr, password: Option<&str>) -> Result<()> {
    let mut entry = Vec::new();
    let (mut first, first_id, _, _) = join_capturing(addr, password, &mut entry).await?;
    let (mut second, second_id, _, _) = join(addr, password).await?;
    let (a, b, c) = (
        chest_id(&entry, LEFT)?,
        chest_id(&entry, RIGHT)?,
        chest_id(&entry, LOCKED)?,
    );
    tokio::try_join!(
        approach(&mut first, first_id),
        approach(&mut second, second_id)
    )?;
    write_packet(&mut second, &Packet::RequestChest(LEFT)).await?;
    if !matches!(next(&mut second, 33).await?, Packet::ChestState { chest, .. } if chest == a) {
        return Err("second player could not open the ingredient chest".into());
    }
    for denied in [
        request(&[a, b], &[(WOOD_GROUP, 5), (3, 1)]),
        request(&[c], &[(9, 2)]),
    ] {
        write_packet(&mut first, &denied).await?;
        if reply(&mut first).await? {
            return Err("crafted from a locked chest or another player's open chest".into());
        }
    }
    write_packet(
        &mut second,
        &Packet::ChestState {
            chest: -1,
            position: [0; 2],
            name: None,
        },
    )
    .await?;
    observe(
        &mut first,
        &Packet::PlayerChest {
            player: second_id,
            chest: -1,
        },
    )
    .await?;
    write_packet(
        &mut first,
        &request(&[b, a], &[(WOOD_GROUP, 10), (3, 2), (IRON_GROUP, 3)]),
    )
    .await?;
    let consumed = [
        chest_slot(b, 0, 0, 0),
        chest_slot(b, 1, 0, 0),
        chest_slot(b, 2, 9, 2),
        chest_slot(a, 1, 3, 10),
        chest_slot(a, 2, 704, 2),
    ];
    tokio::try_join!(
        expect_batch(&mut first, consumed.clone()),
        expect_batch(&mut second, consumed),
    )?;
    if !reply(&mut first).await? {
        return Err("available ingredient groups did not craft".into());
    }
    let contested = request(&[a], &[(3, 6)]);
    tokio::try_join!(
        write_packet(&mut first, &contested),
        write_packet(&mut second, &contested)
    )?;
    let (first_approved, second_approved) =
        tokio::try_join!(reply(&mut first), reply(&mut second))?;
    if first_approved == second_approved {
        return Err("two concurrent requests did not produce exactly one approval".into());
    }
    entry.clear();
    let (_late, _, _, _) = join_capturing(addr, password, &mut entry).await?;
    let (a, b, c) = (
        chest_id(&entry, LEFT)?,
        chest_id(&entry, RIGHT)?,
        chest_id(&entry, LOCKED)?,
    );
    for expected in final_slots(a, b, c) {
        if !entry.contains(&expected) {
            return Err(format!("late join missed {expected:?}").into());
        }
    }
    println!("Both players saw the held chest, lock, and mixed-material withdrawal checks pass.");
    println!(
        "One of two concurrent requests succeeded. Late entry saw the remaining chest stacks."
    );
    Ok(())
}

pub(super) fn check_save(path: &Path) -> Result<()> {
    let world = World::load(path)?;
    let ids = [LEFT, RIGHT, LOCKED].map(|pos| {
        world
            .chests()
            .iter()
            .position(|chest| chest.position == (i32::from(pos[0]), i32::from(pos[1])))
    });
    let [Some(a), Some(b), Some(c)] = ids else {
        return Err("checkpoint is missing an ingredient chest".into());
    };
    for expected in final_slots(a as i16, b as i16, c as i16) {
        if let Packet::ChestItem {
            chest,
            slot,
            item,
            stack,
            ..
        } = expected
        {
            let actual = world.chests()[chest as usize]
                .items
                .iter()
                .find(|stored| stored.slot == u32::from(slot))
                .map_or((0, 0), |stored| (stored.item_type, stored.stack));
            if actual != (i32::from(item), stack) {
                return Err(format!("checkpoint chest {chest}, slot {slot} has {actual:?}").into());
            }
        }
    }
    println!("Reloaded all seven ingredient slots.");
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
    async fn chest_craft_is_atomic_and_persistent() -> Result<()> {
        let world = fixture()?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("chest-craft.wld");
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
        stop.send(()).map_err(|_| "crafting server stopped")?;
        server.await??;
        check_save(&path)
    }
}
