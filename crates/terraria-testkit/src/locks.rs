//! Compare lock transitions on disposable worlds with and without the saved progression flag.
use super::{
    Result,
    entry::visible_tile,
    peers::{join, join_capturing, observe},
    resources::next,
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};
use terraria_network::write_packet;
use terraria_protocol::{LockAction, Packet};
use terraria_world::{Chest, StoredItem, Tile, World};
use tokio::net::TcpStream;

const DOOR: [i16; 2] = [2124, 232];
const LOCKS: [ChestLock; 4] = [
    ChestLock {
        origin: [2199, 232],
        block: 21,
        unlocked: 1,
        locked: 2,
        biome: false,
    },
    ChestLock {
        origin: [2104, 232],
        block: 21,
        unlocked: 3,
        locked: 4,
        biome: false,
    },
    ChestLock {
        origin: [2112, 232],
        block: 21,
        unlocked: 18,
        locked: 23,
        biome: true,
    },
    ChestLock {
        origin: [2116, 232],
        block: 467,
        unlocked: 12,
        locked: 13,
        biome: true,
    },
];

#[derive(Clone, Copy)]
struct ChestLock {
    origin: [i16; 2],
    block: u16,
    unlocked: i16,
    locked: i16,
    biome: bool,
}

impl ChestLock {
    fn cells(self, style: i16) -> impl Iterator<Item = ([i16; 2], Tile)> {
        (0..2).flat_map(move |dx| {
            (0..2).map(move |dy| {
                (
                    [self.origin[0] + dx, self.origin[1] + dy],
                    Tile {
                        block: Some(self.block),
                        frame: Some((style * 36 + dx * 18, dy * 18)),
                        ..Tile::default()
                    },
                )
            })
        })
    }

    fn final_style(self, progressed: bool) -> i16 {
        if self.block == 467 && progressed {
            self.unlocked
        } else {
            self.locked
        }
    }
}

fn fixture(progressed: bool) -> Result<World> {
    let mut bytes = include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec();
    // The compact fixture's header starts at 167 and stores downedPlantBoss at 386.
    bytes[386] = u8::from(progressed);
    let world = World::parse(bytes)?;
    assert_eq!((world.world_data()?.progression[0] & 128) != 0, progressed);
    let mut tiles = BTreeMap::new();
    let mut containers = BTreeMap::new();
    let stone = Tile {
        block: Some(1),
        ..Tile::default()
    };
    for case in LOCKS {
        tiles.extend(case.cells(case.locked));
        for dx in 0..2 {
            tiles.insert([case.origin[0] + dx, case.origin[1] + 2], stone);
        }
        let [x, y] = case.origin.map(i32::from);
        containers.insert(
            (x, y),
            Some(Chest {
                position: (x, y),
                name: format!("Locked {x}"),
                capacity: 40,
                items: vec![StoredItem {
                    slot: 5,
                    stack: 12,
                    prefix: 0,
                    item_type: 3,
                }],
            }),
        );
    }
    let [x, y] = DOOR;
    tiles.insert([x, y - 1], stone);
    tiles.insert([x, y + 3], stone);
    for row in 0..3 {
        tiles.insert(
            [x, y + row],
            Tile {
                block: Some(10),
                frame: Some((0, 594 + row * 18)),
                ..Tile::default()
            },
        );
        tiles.insert([x + 1, y + row], Tile::default());
    }
    Ok(world.with_containers(&tiles, &containers)?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture(true)?, directory, "locks.wld")?;
    let early = directory.join("locks-early.wld");
    fixture(false)?.save(&early)?;
    println!("{}", early.display());
    Ok(())
}

fn matches_tile(log: &[Packet], pos: [i16; 2], expected: Tile) -> bool {
    visible_tile(log, pos)
        .is_some_and(|actual| (actual.block, actual.frame) == (expected.block, expected.frame))
}

async fn chest_patch(socket: &mut TcpStream, case: ChestLock, style: i16) -> Result<()> {
    loop {
        let packet = next(socket, 20).await?;
        let log = std::slice::from_ref(&packet);
        if visible_tile(log, case.origin).is_none() {
            continue;
        }
        if !case
            .cells(style)
            .all(|(pos, tile)| matches_tile(log, pos, tile))
        {
            return Err(format!(
                "incorrect lock frames at {:?} for style {style}: {packet:?}",
                case.origin
            )
            .into());
        }
        return Ok(());
    }
}

pub(super) async fn run(address: SocketAddr, password: Option<&str>) -> Result<()> {
    let mut log = Vec::new();
    let (mut actor, _, _, _) = join_capturing(address, password, &mut log).await?;
    let progressed = log
        .iter()
        .find_map(|p| match p {
            Packet::WorldData(world) => Some(world.progression[0] & 128 != 0),
            _ => None,
        })
        .ok_or("missing world progression")?;
    let (mut observer, _, _, _) = join(address, password).await?;
    for case in LOCKS {
        let can_unlock = !case.biome || progressed;
        let unlock = Packet::TileLock {
            action: LockAction::UnlockChest,
            position: case.origin,
        };
        write_packet(&mut actor, &unlock).await?;
        chest_patch(
            &mut actor,
            case,
            if can_unlock {
                case.unlocked
            } else {
                case.locked
            },
        )
        .await?;
        if can_unlock {
            observe(&mut observer, &unlock).await?;
            chest_patch(&mut observer, case, case.unlocked).await?;
            write_packet(&mut actor, &Packet::RequestChest(case.origin)).await?;
            if !matches!(next(&mut actor, 33).await?, Packet::ChestState { position, .. } if position == case.origin)
            {
                return Err("unlocked chest did not reopen".into());
            }
            write_packet(
                &mut actor,
                &Packet::ChestState {
                    chest: -1,
                    position: [0; 2],
                    name: None,
                },
            )
            .await?;

            let lock = Packet::TileLock {
                action: LockAction::LockChest,
                position: case.origin,
            };
            write_packet(&mut actor, &lock).await?;
            chest_patch(&mut actor, case, case.locked).await?;
            observe(&mut observer, &lock).await?;
            chest_patch(&mut observer, case, case.locked).await?;
            write_packet(&mut actor, &lock).await?;
            chest_patch(&mut actor, case, case.locked).await?;
            if case.final_style(progressed) == case.unlocked {
                write_packet(&mut actor, &unlock).await?;
                chest_patch(&mut actor, case, case.unlocked).await?;
            }
        }
    }

    let point = [DOOR[0], DOOR[1] + 2];
    let door = Packet::TileLock {
        action: LockAction::UnlockDoor,
        position: point,
    };
    write_packet(&mut actor, &door).await?;
    observe(&mut observer, &door).await?;
    write_packet(
        &mut actor,
        &Packet::DoorToggle {
            action: 0,
            position: point,
            facing_right: true,
        },
    )
    .await?;
    write_packet(&mut actor, &Packet::Ping).await?;
    observe(&mut actor, &Packet::Ping).await?;

    log.clear();
    let (_late, _, _, _) = join_capturing(address, password, &mut log).await?;
    for case in LOCKS {
        if !case
            .cells(case.final_style(progressed))
            .all(|(pos, tile)| matches_tile(&log, pos, tile))
        {
            return Err(format!("late join missed lock state for {:?}", case.origin).into());
        }
        let record = log
            .iter()
            .find_map(|packet| match packet {
                Packet::TileSection(section) => {
                    section.chests.iter().find(|c| c.position == case.origin)
                }
                _ => None,
            })
            .ok_or("late join missed the chest record")?;
        let item = Packet::ChestItem {
            chest: record.index,
            slot: 5,
            stack: 12,
            prefix: 0,
            item: 3,
        };
        if !log.contains(&item) {
            return Err("lock transition lost the contents".into());
        }
    }
    let [x, y] = DOOR;
    for dx in 0..2 {
        for dy in 0..3 {
            let tile = Tile {
                block: Some(11),
                frame: Some((dx * 18, 648 + dy * 18)),
                ..Tile::default()
            };
            if !matches_tile(&log, [x + dx, y + dy], tile) {
                return Err(
                    format!("late join missed unlocked door at {:?}", [x + dx, y + dy]).into(),
                );
            }
        }
    }
    println!(
        "Shared chest locks, progression checks, and temple-door unlock passed with Plantera defeated = {progressed}."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use terraria_network::read_frame;
    use tokio::{
        net::TcpListener,
        sync::oneshot,
        time::{Duration, timeout},
    };

    #[tokio::test]
    async fn lock_frames_and_contents_survive_save_with_both_progression_states() -> Result<()> {
        for progressed in [false, true] {
            let directory = tempfile::tempdir()?;
            let path = directory.path().join("locks.wld");
            let world = fixture(progressed)?;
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
                let (mut client, _, _, _) = join(address, None).await?;
                write_packet(&mut client, &Packet::RequestChest(LOCKS[0].origin)).await?;
                write_packet(&mut client, &Packet::Ping).await?;
                loop {
                    let frame = read_frame(&mut client)
                        .await?
                        .ok_or("EOF checking locked storage")?;
                    assert!(
                        !matches!(frame.id, 2 | 33),
                        "locked chest opened or client disconnected"
                    );
                    if frame.id == 154 {
                        break;
                    }
                }
                Ok::<_, Box<dyn std::error::Error>>(())
            })
            .await??;
            stop.send(()).map_err(|_| "server stopped before save")?;
            server.await??;
            let saved = World::load(path)?;
            for case in LOCKS {
                for ([x, y], expected) in case.cells(case.final_style(progressed)) {
                    let tile = saved.tile(x as u32, y as u32)?;
                    assert_eq!((tile.block, tile.frame), (expected.block, expected.frame));
                }
                let [x, y] = case.origin.map(i32::from);
                let chest = saved
                    .chests()
                    .iter()
                    .find(|c| c.position == (x, y))
                    .ok_or("missing saved chest")?;
                assert_eq!((chest.items[0].slot, chest.items[0].stack), (5, 12));
            }
            let door = saved.tile(DOOR[0] as u32, DOOR[1] as u32)?;
            assert_eq!((door.block, door.frame), (Some(11), Some((0, 648))));
        }
        Ok(())
    }
}
