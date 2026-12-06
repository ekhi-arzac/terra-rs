//! Plant forest saplings, grow one with fertilizer, and harvest its shared wood.
use super::{
    Result,
    construction::edit,
    entry::visible_tile,
    peers::{join, join_capturing, observe},
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};
use terraria_network::{read_frame, write_packet};
use terraria_protocol::{Packet, ProjectileKey, ProjectileRemove, ProjectileSync, Vitals};
use terraria_world::{Tile, World};
use tokio::net::TcpStream;

const GROW: [i16; 2] = [2105, 233];
const HARVEST: [i16; 2] = [2113, 233];
const KEEP: [i16; 2] = [2121, 233];
const UNSUPPORTED: [i16; 2] = [2126, 233];

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut ground = BTreeMap::new();
    for x in 2101..=2129 {
        for y in 213..=238 {
            let block = match y {
                234 if x != UNSUPPORTED[0] => Some(2),
                234..=238 => Some(0),
                _ => None,
            };
            ground.insert(
                [x, y],
                Tile {
                    block,
                    ..Tile::default()
                },
            );
        }
    }
    // Keep this sapling pending through the save and reload.
    ground.insert(
        [KEEP[0], KEEP[1] - 4],
        Tile {
            block: Some(1),
            ..Tile::default()
        },
    );
    Ok(world.with_edits(&ground, &BTreeMap::new())?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "saplings.wld")
}

fn check_sapling(bottom: Tile, top: Tile) -> Result<()> {
    if bottom.block != Some(20)
        || top.block != Some(20)
        || !matches!((bottom.frame, top.frame), (Some((a @ (0 | 18 | 36), 18)), Some((b, 0))) if a == b)
    {
        return Err(format!("invalid forest sapling {bottom:?} / {top:?}").into());
    }
    Ok(())
}

async fn see_placement(socket: &mut TcpStream, bottom: [i16; 2], request: &Packet) -> Result<()> {
    while let Some(frame) = read_frame(socket).await? {
        match frame.id {
            2 => return Err("server disconnected a sapling observer".into()),
            17 if &Packet::decode(&frame)? == request => return Ok(()),
            20 => {
                let patch = [Packet::decode(&frame)?];
                if let (Some(base), Some(top)) = (
                    visible_tile(&patch, bottom),
                    visible_tile(&patch, [bottom[0], bottom[1] - 1]),
                ) && base.block == Some(20)
                {
                    return check_sapling(base, top);
                }
            }
            _ => {}
        }
    }
    Err("EOF observing a sapling placement".into())
}

async fn see_tree(socket: &mut TcpStream, base: [i16; 2]) -> Result<()> {
    while let Some(frame) = read_frame(socket).await? {
        match frame.id {
            2 => return Err("server disconnected before tree growth".into()),
            20 => {
                let patch = [Packet::decode(&frame)?];
                if visible_tile(&patch, base).is_some_and(|tile| tile.block == Some(5)) {
                    let length = (0..20)
                        .take_while(|dy| {
                            visible_tile(&patch, [base[0], base[1] - dy])
                                .is_some_and(|tile| tile.block == Some(5))
                        })
                        .count();
                    if !(5..=17).contains(&length) {
                        return Err(format!("unexpected grown trunk length {length}").into());
                    }
                    println!("Observed a forest tree with {length} trunk tiles.");
                    return Ok(());
                }
            }
            _ => {}
        }
    }
    Err("EOF observing tree growth".into())
}

async fn fertilize(
    owner: &mut TcpStream,
    observer: &mut TcpStream,
    player: u8,
    base: [i16; 2],
    index: u16,
) -> Result<()> {
    let shot = ProjectileSync {
        key: ProjectileKey {
            spawner: player,
            index,
            generation: 1,
        },
        position: base.map(|n| f32::from(n) * 16. + 2.),
        velocity: [0.; 2],
        kind: 1019,
        ai: [None; 3],
        banner: None,
        damage: None,
        knockback: None,
        original_damage: None,
    };
    write_packet(owner, &Packet::ProjectileSync(shot)).await?;
    tokio::try_join!(see_tree(owner, base), see_tree(observer, base))?;
    write_packet(
        owner,
        &Packet::ProjectileRemove(ProjectileRemove {
            key: shot.key,
            position: shot.position,
        }),
    )
    .await?;
    Ok(())
}

async fn see_wood(socket: &mut TcpStream) -> Result<i16> {
    while let Some(frame) = read_frame(socket).await? {
        if frame.id == 2 {
            return Err("server disconnected before harvest".into());
        }
        if frame.id == 21
            && let Packet::DroppedItem(item) = Packet::decode(&frame)?
            && item.item == 9
            && item.stack > 0
        {
            return Ok(item.slot);
        }
    }
    Err("EOF observing harvested wood".into())
}

pub(super) async fn run(addr: SocketAddr, password: Option<&str>) -> Result<()> {
    let (mut owner, player, _, _) = join(addr, password).await?;
    let (mut observer, _, _, _) = join(addr, password).await?;
    for cell in [GROW, HARVEST, KEEP] {
        let plant = edit(1, cell, 20);
        write_packet(&mut owner, &plant).await?;
        see_placement(&mut observer, cell, &plant).await?;
    }
    write_packet(&mut owner, &edit(1, UNSUPPORTED, 20)).await?;
    let marker = Packet::Life(Vitals {
        player,
        current: 99,
        maximum: 100,
    });
    write_packet(&mut owner, &marker).await?;
    observe(&mut observer, &marker).await?;
    let mut snapshot = Vec::new();
    let (late, _, _, _) = join_capturing(addr, password, &mut snapshot).await?;
    for [x, y] in [GROW, HARVEST, KEEP] {
        check_sapling(
            visible_tile(&snapshot, [x, y]).ok_or("missing sapling base section")?,
            visible_tile(&snapshot, [x, y - 1]).ok_or("missing sapling top section")?,
        )?;
    }
    if visible_tile(&snapshot, UNSUPPORTED).is_none_or(|tile| tile.block.is_some()) {
        return Err("sapling placed on plain dirt".into());
    }
    drop(late);
    fertilize(&mut owner, &mut observer, player, GROW, 0).await?;
    fertilize(&mut owner, &mut observer, player, HARVEST, 1).await?;
    write_packet(&mut owner, &edit(0, HARVEST, 0)).await?;
    let (a, b) = tokio::try_join!(see_wood(&mut owner), see_wood(&mut observer))?;
    if a != b {
        return Err("clients observed different wood drops from the same harvest".into());
    }
    let mut log = Vec::new();
    let (_late, _, _, _) = join_capturing(addr, password, &mut log).await?;
    if visible_tile(&log, GROW).is_none_or(|tile| tile.block != Some(5))
        || visible_tile(&log, HARVEST).is_none_or(|tile| tile.block.is_some())
    {
        return Err("late join did not receive the grown and harvested tree states".into());
    }
    Ok(())
}

pub(super) fn check_save(path: &Path) -> Result<()> {
    let world = World::load(path)?;
    let tile = |[x, y]: [i16; 2]| world.tile(x as u32, y as u32);
    check_sapling(tile(KEEP)?, tile([KEEP[0], KEEP[1] - 1])?)?;
    if tile(GROW)?.block != Some(5)
        || tile(HARVEST)?.block.is_some()
        || tile(UNSUPPORTED)?.block.is_some()
        || !world.forest_saplings().contains(&KEEP)
    {
        return Err("saved growth fixture has wrong tree or rejected sapling state".into());
    }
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
    async fn planted_grown_and_harvested_trees_sync_and_reload() -> Result<()> {
        let world = fixture()?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("saplings.wld");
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
            .map_err(|_| "sapling server stopped before shutdown")?;
        server.await??;
        check_save(&path)
    }
}
