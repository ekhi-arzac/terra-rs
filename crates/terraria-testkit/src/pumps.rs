//! Compare switch-driven pump transfers across a section boundary.
use super::{
    Result,
    construction::edit,
    entry::visible_tile,
    peers::{join, join_capturing},
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};
use terraria_network::{read_frame, write_packet};
use terraria_protocol::{Packet, Vitals};
use terraria_world::{Liquid, Tile, World};
use tokio::net::TcpStream;

const INLET: i16 = 2194;
const OUTLET: i16 = 2206;
const CAPACITY: i16 = 247;
const PLACED_INLET: [i16; 2] = [2199, 254];
const PLACED_OUTLET: [i16; 2] = [2204, 254];
const CIRCUITS: [(i16, Liquid, Option<Liquid>, bool); 7] = [
    (199, Liquid::Water, None, true),
    (207, Liquid::Lava, None, true),
    (215, Liquid::Honey, None, true),
    (223, Liquid::Shimmer, None, true),
    (231, Liquid::Water, Some(Liquid::Honey), true),
    (239, Liquid::Water, None, false),
    (CAPACITY, Liquid::Water, Some(Liquid::Water), true),
];

fn footprint(x: i16, y: i16) -> [[i16; 2]; 4] {
    [[x, y + 1], [x + 1, y + 1], [x, y], [x + 1, y]]
}

fn press_at(y: i16) -> [i16; 2] {
    [2197, y + 1]
}

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut tiles = BTreeMap::new();
    for (y, fill, outlet_fill, connected) in CIRCUITS {
        for x in INLET - 1..=OUTLET + 2 {
            for row in y - 1..=y + 2 {
                let wall = x <= INLET + 2 || x >= OUTLET - 1;
                let wire = if row != y + 1 {
                    0
                } else if x < OUTLET - 1 || connected {
                    2
                } else {
                    4
                };
                tiles.insert(
                    [x, row],
                    Tile {
                        block: wall.then_some(1),
                        flags: [0, wire, 0, 0],
                        ..Tile::default()
                    },
                );
            }
        }
        for (x, block, liquid) in [(INLET, 142, Some(fill)), (OUTLET, 143, outlet_fill)] {
            for point @ [px, py] in footprint(x, y) {
                let tile = tiles.get_mut(&point).unwrap();
                tile.block = Some(block);
                tile.frame = Some(((px - x) * 18, (py - y) * 18));
                let amount = if x == OUTLET && y == py { 200 } else { 255 };
                tile.liquid = liquid.map(|kind| (kind, amount));
            }
        }
        let switch = tiles.get_mut(&press_at(y)).unwrap();
        switch.block = Some(136);
        switch.frame = Some((0, 0));
        switch.wall = 4;
    }
    for [x, y] in [PLACED_INLET, PLACED_OUTLET] {
        for pos in footprint(x, y) {
            tiles.insert(pos, Tile::default());
        }
        for col in x..=x + 1 {
            tiles.insert(
                [col, y + 2],
                Tile {
                    block: Some(1),
                    ..Tile::default()
                },
            );
        }
    }
    Ok(world.with_edits(&tiles, &BTreeMap::new())?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "pumps.wld")
}

fn check_tiles(mut tile_at: impl FnMut([i16; 2]) -> Result<Tile>) -> Result<()> {
    for (y, fill, outlet_fill, connected) in CIRCUITS {
        let transferred = connected && outlet_fill.is_none();
        for (x, block, expected) in [
            (INLET, 142, (!transferred).then_some(fill)),
            (
                OUTLET,
                143,
                if transferred { Some(fill) } else { outlet_fill },
            ),
        ] {
            let mut total = 0u16;
            for position in footprint(x, y) {
                let tile = tile_at(position)?;
                let amount = if x == OUTLET && outlet_fill.is_some() && position[1] == y {
                    200
                } else {
                    255
                };
                let expected_liquid = if y == CAPACITY && x == OUTLET {
                    Some((fill, 255))
                } else {
                    expected.map(|kind| (kind, amount))
                };
                let matches = if y == CAPACITY && x == INLET {
                    tile.liquid.is_none_or(|(kind, _)| kind == fill)
                } else {
                    tile.liquid == expected_liquid
                };
                if tile.block != Some(block) || !matches {
                    return Err(format!(
                        "pump at {position:?} expected {expected_liquid:?}, saw {tile:?}"
                    )
                    .into());
                }
                total += u16::from(tile.liquid.map_or(0, |(_, amount)| amount));
            }
            if y == CAPACITY && x == INLET && total != 910 {
                return Err(format!("expected 910 water left at the inlet, saw {total}").into());
            }
        }
    }
    for [x, y] in [PLACED_INLET, PLACED_OUTLET] {
        for pos @ [px, py] in footprint(x, y) {
            let tile = tile_at(pos)?;
            let expected = ([x, y] == PLACED_OUTLET).then_some(143);
            if tile.block != expected
                || tile.frame != expected.map(|_| ((px - x) * 18, (py - y) * 18))
            {
                return Err(
                    format!("wrong pump placement or recovery at {pos:?}: {tile:?}").into(),
                );
            }
        }
    }
    Ok(())
}

async fn observe_filled_outlets(socket: &mut TcpStream, marker: Option<&Packet>) -> Result<()> {
    let mut expected = BTreeMap::new();
    for (y, kind, outlet, connected) in CIRCUITS {
        if y == CAPACITY {
            expected.extend([[OUTLET, y], [OUTLET + 1, y]].map(|pos| (pos, kind)));
        } else if connected && outlet.is_none() {
            expected.extend(footprint(OUTLET, y).map(|pos| (pos, kind)));
        }
    }
    let mut processed = marker.is_none();
    while !expected.is_empty() || !processed {
        let frame = read_frame(socket)
            .await?
            .ok_or("EOF watching pump transfers")?;
        if frame.id == 2 {
            return Err("server disconnected a pump observer".into());
        }
        if frame.id == 16 && marker == Some(&Packet::decode(&frame)?) {
            processed = true;
        }
        if frame.id == 82 && frame.payload.starts_with(&[0, 0]) {
            let Packet::LiquidBatch(changes) = Packet::decode(&frame)? else {
                continue;
            };
            for change in changes {
                if change.amount == 255 && expected.get(&change.position) == Some(&change.kind) {
                    expected.remove(&change.position);
                }
            }
        }
    }
    Ok(())
}

async fn observe_placement(
    socket: &mut TcpStream,
    origin: [i16; 2],
    request: &Packet,
) -> Result<()> {
    let Packet::ObjectPlacement { tile, .. } = request else {
        return Err("invalid pump placement request".into());
    };
    while let Some(frame) = read_frame(socket).await? {
        match frame.id {
            2 => return Err("server disconnected a pump builder".into()),
            79 if &Packet::decode(&frame)? == request => return Ok(()),
            20 if visible_tile(&[Packet::decode(&frame)?], origin)
                .is_some_and(|t| t.block == Some(*tile as u16) && t.frame == Some((0, 0))) =>
            {
                return Ok(());
            }
            _ => {}
        }
    }
    Err("EOF waiting for pump placement".into())
}

async fn observe_recovery(socket: &mut TcpStream) -> Result<i16> {
    while let Some(frame) = read_frame(socket).await? {
        if frame.id == 2 {
            return Err("server disconnected after pump mining".into());
        }
        if frame.id == 21
            && let Packet::DroppedItem(item) = Packet::decode(&frame)?
            && item.item == 581
            && item.stack == 1
        {
            return Ok(item.slot);
        }
    }
    Err("EOF waiting for inlet pump recovery".into())
}

pub(super) async fn run(addr: SocketAddr, password: Option<&str>) -> Result<()> {
    let (mut editor, slot, _, _) = join(addr, password).await?;
    let (mut observer, _, _, _) = join(addr, password).await?;
    for (y, _, _, _) in CIRCUITS {
        write_packet(&mut editor, &Packet::HitSwitch(press_at(y))).await?;
    }
    let marker = Packet::Life(Vitals {
        player: slot,
        current: 99,
        maximum: 100,
    });
    write_packet(&mut editor, &marker).await?;
    tokio::try_join!(
        observe_filled_outlets(&mut editor, None),
        observe_filled_outlets(&mut observer, Some(&marker)),
    )?;
    for (origin @ [x, y], tile) in [(PLACED_INLET, 142), (PLACED_OUTLET, 143)] {
        let request = Packet::ObjectPlacement {
            position: [x, y + 1],
            tile,
            style: 0,
            alternate: 0,
            random: 0,
            facing_right: false,
        };
        write_packet(&mut editor, &request).await?;
        observe_placement(&mut observer, origin, &request).await?;
    }
    let [x, y] = PLACED_INLET;
    write_packet(&mut editor, &edit(0, [x + 1, y + 1], 0)).await?;
    let (a, b) = tokio::try_join!(
        observe_recovery(&mut editor),
        observe_recovery(&mut observer)
    )?;
    if a != b {
        return Err("players saw different inlet pump drops".into());
    }
    let mut entry = Vec::new();
    let (_late, _, _, _) = join_capturing(addr, password, &mut entry).await?;
    check_tiles(|position| visible_tile(&entry, position).ok_or("missing pump section".into()))?;
    println!("Both players saw the four transfers and the capacity-limited transfer.");
    println!("The late entrant also saw the two blocked circuits and the conserved water.");
    println!("Placed both pump types and recovered the cross-section inlet from a corner.");
    Ok(())
}

pub(super) fn check_save(path: &Path) -> Result<()> {
    let world = World::load(path)?;
    check_tiles(|[x, y]| Ok(world.tile(x as u32, y as u32)?))?;
    println!("Reloaded the pump footprints, liquid amounts, and mined inlet site.");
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
    async fn switch_driven_pumps_sync_and_persist() -> Result<()> {
        let world = fixture()?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("pumps.wld");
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
        stop.send(()).map_err(|_| "pump server stopped")?;
        server.await??;
        check_save(&path)
    }
}
