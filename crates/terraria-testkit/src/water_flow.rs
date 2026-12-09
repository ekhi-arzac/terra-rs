//! Observe open-channel flow and falling-liquid reactions after tile edits.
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

const SOURCE_Y: i16 = 228;
const GATE_Y: i16 = 229;
const BASIN_Y: i16 = 233;
const CHANNELS: [(Liquid, i16); 4] = [
    (Liquid::Water, 2199),
    (Liquid::Lava, 2220),
    (Liquid::Honey, 2230),
    (Liquid::Shimmer, 2240),
];
const MIXES: [(i16, Liquid, Liquid, u16); 5] = [
    (2210, Liquid::Water, Liquid::Lava, 56),
    (2214, Liquid::Water, Liquid::Lava, 56),
    (2250, Liquid::Water, Liquid::Honey, 229),
    (2254, Liquid::Honey, Liquid::Lava, 230),
    (2258, Liquid::Water, Liquid::Shimmer, 659),
];
const MINE: [i16; 2] = [MIXES[1].0, BASIN_Y];

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut tile_edits = BTreeMap::new();
    for (kind, column) in CHANNELS {
        for x in column - 2..=column + 4 {
            for y in 226..=235 {
                let chute = x == column && (SOURCE_Y..BASIN_Y).contains(&y) && y != GATE_Y;
                let basin = y == BASIN_Y && (column..=column + 2).contains(&x);
                let tile = Tile {
                    block: (!chute && !basin).then_some(1),
                    liquid: ([x, y] == [column, SOURCE_Y]).then_some((kind, 255)),
                    ..Tile::default()
                };
                tile_edits.insert([x, y], tile);
            }
        }
    }
    for (column, upper, lower, _) in MIXES {
        for x in column - 1..=column + 1 {
            for y in SOURCE_Y - 1..=BASIN_Y + 1 {
                let wall = x != column || matches!(y, 227 | GATE_Y | 234);
                let liquid = if [x, y] == [column, SOURCE_Y] {
                    Some((upper, 255))
                } else if [x, y] == [column, BASIN_Y] {
                    Some((lower, 255))
                } else {
                    None
                };
                tile_edits.insert(
                    [x, y],
                    Tile {
                        block: wall.then_some(1),
                        liquid,
                        ..Default::default()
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

async fn observe_flow(socket: &mut TcpStream, target_kind: Liquid, column: i16) -> Result<[u8; 3]> {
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
            if amount != 0 && kind != target_kind {
                continue;
            }
            if position == [column, SOURCE_Y] {
                source = amount;
            }
            if position[1] == BASIN_Y && (column..=column + 2).contains(&position[0]) {
                basin[(position[0] - column) as usize] = amount;
            }
        }
        if source == 0 && basin == [85; 3] {
            return Ok(basin);
        }
    }
    Err("EOF while observing the draining reservoir".into())
}

async fn observe_mixture(socket: &mut TcpStream, position: [i16; 2], block: u16) -> Result<()> {
    while let Some(frame) = read_frame(socket).await? {
        if frame.id == 2 {
            return Err("server disconnected a mixing observer".into());
        }
        if frame.id == 20
            && visible_tile(&[Packet::decode(&frame)?], position)
                .is_some_and(|tile| tile.block == Some(block) && tile.liquid.is_none())
        {
            return Ok(());
        }
    }
    Err(format!("EOF while observing liquid reaction at {position:?}").into())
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
    for (kind, column) in CHANNELS {
        write_packet(&mut editor, &edit(4, [column, GATE_Y], 0)).await?;
        let (a, b) = tokio::try_join!(
            observe_flow(&mut editor, kind, column),
            observe_flow(&mut observer, kind, column)
        )?;
        println!("{kind:?} settled to {a:?} and {b:?} on the connected sockets.");
    }
    for (column, upper, lower, block) in MIXES {
        let point = [column, BASIN_Y];
        write_packet(&mut editor, &edit(4, [column, GATE_Y], 0)).await?;
        tokio::try_join!(
            observe_mixture(&mut editor, point, block),
            observe_mixture(&mut observer, point, block)
        )?;
        println!("{upper:?} above {lower:?} produced tile {block}.");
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
    check_tiles(|position| {
        visible_tile(&entry, position).ok_or("missing liquid fixture section".into())
    })
}

fn check_tiles(mut tile_at: impl FnMut([i16; 2]) -> Result<Tile>) -> Result<()> {
    for (kind, column) in CHANNELS {
        if tile_at([column, SOURCE_Y])?.liquid.is_some()
            || tile_at([column, GATE_Y])?.block.is_some()
        {
            return Err(format!("{kind:?} reservoir did not drain through the open gate").into());
        }
        for x in column..=column + 2 {
            let state = tile_at([x, BASIN_Y])?.liquid;
            if state != Some((kind, 85)) {
                return Err(format!("wrong {kind:?} basin state at {x}: {state:?}").into());
            }
        }
    }
    for (column, _, _, product) in MIXES {
        let point = [column, BASIN_Y];
        let expected = (point != MINE).then_some(product);
        let tile = tile_at(point)?;
        if tile.block != expected || tile.liquid.is_some() {
            return Err(
                format!("reaction at {point:?} had the wrong block or liquid: {tile:?}").into(),
            );
        }
    }
    Ok(())
}

pub(super) fn check_save(path: &Path) -> Result<()> {
    let world = World::load(path)?;
    check_tiles(|[x, y]| Ok(world.tile(x as u32, y as u32)?))?;
    println!("Reloaded all four basins and five reaction sites.");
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
    async fn four_liquids_flow_mix_and_persist() -> Result<()> {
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
