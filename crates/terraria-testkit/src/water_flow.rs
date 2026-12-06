//! Observe ordinary water draining across a section boundary after a tile edit.
use super::{
    Result,
    construction::edit,
    entry::visible_tile,
    peers::{join, join_capturing},
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};
use terraria_network::{read_frame, write_packet};
use terraria_protocol::{LiquidUpdate, Packet};
use terraria_world::{Liquid, Tile, World};
use tokio::net::TcpStream;

const SOURCE: [i16; 2] = [2199, 228];
const GATE: [i16; 2] = [2199, 229];
const BASIN: [[i16; 2]; 3] = [[2199, 233], [2200, 233], [2201, 233]];
const MIX: [i16; 2] = [2210, 233];
const MINE: [i16; 2] = [2214, 233];

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut tile_edits = BTreeMap::new();
    for x in 2197..=2203 {
        for y in 226..=235 {
            let point = [x, y];
            let chute = x == SOURCE[0] && (228..233).contains(&y) && point != GATE;
            let basin = BASIN.contains(&point);
            let tile = Tile {
                block: (!chute && !basin).then_some(1),
                liquid: (point == SOURCE).then_some((Liquid::Water, 255)),
                ..Tile::default()
            };
            tile_edits.insert(point, tile);
        }
    }
    for [center, floor] in [MIX, MINE] {
        for x in center - 1..=center + 1 {
            for y in floor - 6..=floor + 1 {
                let wall = x != center || y == floor - 6 || y == floor - 4 || y == floor + 1;
                let liquid = if x == center && y == floor - 5 {
                    Some((Liquid::Water, 255))
                } else if [x, y] == [center, floor] {
                    Some((Liquid::Lava, 255))
                } else {
                    None
                };
                tile_edits.insert(
                    [x, y],
                    Tile {
                        block: wall.then_some(1),
                        liquid,
                        ..Tile::default()
                    },
                );
            }
        }
    }
    Ok(world.with_edits(&tile_edits, &BTreeMap::new())?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "water-flow.wld")
}

fn settled(source: u8, amounts: [u8; 3]) -> bool {
    source == 0 && amounts == [85; 3]
}

fn amount(tile: Tile) -> Option<u8> {
    match tile.liquid {
        Some((Liquid::Water, amount)) => Some(amount),
        None => Some(0),
        _ => None,
    }
}

async fn observe_flow(socket: &mut TcpStream) -> Result<[u8; 3]> {
    let (mut source, mut basin) = (255, [0; 3]);
    while let Some(frame) = read_frame(socket).await? {
        if frame.id == 2 {
            return Err("server disconnected a flow observer".into());
        }
        let Packet::LiquidBatch(changes) = (if frame.id == 82 && frame.payload.starts_with(&[0, 0])
        {
            Packet::decode(&frame)?
        } else {
            continue;
        }) else {
            continue;
        };
        for LiquidUpdate {
            position,
            amount,
            kind,
        } in changes
        {
            if kind != Liquid::Water {
                continue;
            }
            if position == SOURCE {
                source = amount;
            }
            if let Some(index) = BASIN.iter().position(|&cell| cell == position) {
                basin[index] = amount;
            }
        }
        if settled(source, basin) {
            return Ok(basin);
        }
    }
    Err("EOF while observing the draining reservoir".into())
}

async fn observe_obsidian(socket: &mut TcpStream, position: [i16; 2]) -> Result<()> {
    while let Some(frame) = read_frame(socket).await? {
        if frame.id == 2 {
            return Err("server disconnected a mixing observer".into());
        }
        if frame.id == 20
            && visible_tile(&[Packet::decode(&frame)?], position)
                .is_some_and(|tile| tile.block == Some(56) && tile.liquid.is_none())
        {
            return Ok(());
        }
    }
    Err("EOF while observing the new obsidian".into())
}

async fn observe_obsidian_item(socket: &mut TcpStream) -> Result<i16> {
    while let Some(frame) = read_frame(socket).await? {
        if frame.id == 2 {
            return Err("server disconnected after mining obsidian".into());
        }
        if frame.id == 21
            && let Packet::DroppedItem(item) = Packet::decode(&frame)?
            && item.item == 173
            && item.stack == 1
        {
            return Ok(item.slot);
        }
    }
    Err("EOF while observing obsidian recovery".into())
}

pub(super) async fn run(addr: SocketAddr, password: Option<&str>) -> Result<()> {
    let (mut editor, _, _, _) = join(addr, password).await?;
    let (mut observer, _, _, _) = join(addr, password).await?;
    write_packet(&mut editor, &edit(4, GATE, 0)).await?;
    let (a, b) = tokio::try_join!(observe_flow(&mut editor), observe_flow(&mut observer))?;
    println!("Connected players saw the reservoir drain into the basin: {a:?}, {b:?}.");
    for point @ [x, y] in [MIX, MINE] {
        write_packet(&mut editor, &edit(4, [x, y - 4], 0)).await?;
        tokio::try_join!(
            observe_obsidian(&mut editor, point),
            observe_obsidian(&mut observer, point)
        )?;
    }
    write_packet(&mut editor, &edit(0, MINE, 0)).await?;
    let (a, b) = tokio::try_join!(
        observe_obsidian_item(&mut editor),
        observe_obsidian_item(&mut observer)
    )?;
    if a != b {
        return Err("observers saw different obsidian drops".into());
    }
    println!(
        "Both players saw obsidian form in two cells and received the same item from mining one."
    );
    let mut entry = Vec::new();
    let (_late, _, _, _) = join_capturing(addr, password, &mut entry).await?;
    let source = visible_tile(&entry, SOURCE).and_then(amount);
    let basin = BASIN.map(|pos| {
        visible_tile(&entry, pos)
            .and_then(amount)
            .unwrap_or_default()
    });
    if source != Some(0) || !settled(0, basin) {
        return Err(
            format!("late join missed settled water: source={source:?}, basin={basin:?}").into(),
        );
    }
    for (point, block) in [(MIX, Some(56)), (MINE, None)] {
        if visible_tile(&entry, point)
            .is_none_or(|tile| tile.block != block || tile.liquid.is_some())
        {
            return Err(format!("late join missed the converted lava cell at {point:?}").into());
        }
    }
    Ok(())
}

pub(super) fn check_save(path: &Path) -> Result<()> {
    let world = World::load(path)?;
    let tile = |[x, y]: [i16; 2]| world.tile(x as u32, y as u32);
    let source = amount(tile(SOURCE)?);
    let basin = [
        amount(tile(BASIN[0])?).unwrap_or_default(),
        amount(tile(BASIN[1])?).unwrap_or_default(),
        amount(tile(BASIN[2])?).unwrap_or_default(),
    ];
    if source != Some(0) || tile(GATE)?.block.is_some() || !settled(0, basin) {
        return Err(format!("unexpected saved water: source={source:?}, basin={basin:?}").into());
    }
    for (point, block) in [(MIX, Some(56)), (MINE, None)] {
        let tile = tile(point)?;
        if tile.block != block || tile.liquid.is_some() {
            return Err(
                format!("saved lava cell at {point:?} had the wrong block or liquid").into(),
            );
        }
    }
    println!("Reloaded basin amounts {basin:?}.");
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
    async fn water_flow_and_obsidian_creation_are_shared_and_saved() -> Result<()> {
        let world = fixture()?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("water-flow.wld");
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
        stop.send(()).map_err(|_| "water-flow server stopped")?;
        server.await??;
        check_save(&path)
    }
}
