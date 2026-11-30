//! Shared platform placement, framing and item recovery on the entry fixture.
use super::{
    Result,
    construction::{edit, send_edit},
    entry::visible_tile,
    peers::{join, join_capturing},
};
use std::net::SocketAddr;
use terraria_network::{read_frame, write_packet};
use terraria_protocol::Packet;
use terraria_world::Tile;
use tokio::net::TcpStream;

const LEFT: [i16; 2] = [2199, 228];
const MIDDLE: [i16; 2] = [2200, 228];
const RIGHT: [i16; 2] = [2201, 228];
const OTHER_STYLE: [i16; 2] = [2220, 228];
const WRONG_WAY: [i16; 2] = [2230, 228];
const STAIR: [i16; 2] = [2240, 228];
const LANDING: [i16; 2] = [2241, 229];

async fn place(
    builder: &mut TcpStream,
    viewer: &mut TcpStream,
    position: [i16; 2],
    style: u8,
    frame_x: i16,
) -> Result<()> {
    // The standard tile placement packet carries the platform's material index in its style byte.
    let mut packet = edit(1, position, 19);
    if let Packet::TileChange { style: value, .. } = &mut packet {
        *value = style;
    }
    write_packet(builder, &packet).await?;
    loop {
        let frame = read_frame(viewer)
            .await?
            .ok_or("EOF waiting for platform")?;
        match frame.id {
            2 => return Err("disconnected during platform placement".into()),
            17 | 20 => {
                let reply = Packet::decode(&frame)?;
                if reply == packet
                    || visible_tile(&[reply], position).is_some_and(|tile| {
                        tile.block == Some(19)
                            && tile.frame == Some((frame_x, i16::from(style) * 18))
                    })
                {
                    return Ok(());
                }
            }
            _ => {}
        }
    }
}

async fn recover(
    builder: &mut TcpStream,
    viewer: &mut TcpStream,
    position: [i16; 2],
    item: i16,
) -> Result<()> {
    let request = edit(0, position, 0);
    write_packet(builder, &request).await?;
    let mut removed = false;
    let mut dropped = false;
    while !removed || !dropped {
        let frame = read_frame(viewer)
            .await?
            .ok_or("EOF waiting for platform recovery")?;
        match frame.id {
            2 => return Err("disconnected during platform removal".into()),
            17 | 20 => {
                let packet = Packet::decode(&frame)?;
                removed |= packet == request
                    || visible_tile(&[packet], position).is_some_and(|tile| tile.block.is_none());
            }
            21 => {
                if let Packet::DroppedItem(drop) = Packet::decode(&frame)? {
                    let nearby = drop
                        .position
                        .into_iter()
                        .zip(position)
                        .all(|(pixels, tile)| (pixels - f32::from(tile) * 16.).abs() <= 32.);
                    dropped |= drop.item == item && drop.stack == 1 && nearby;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

type ExpectedPlatform = ([i16; 2], Option<(i16, i16)>, u8);
const FINAL: [ExpectedPlatform; 7] = [
    (LEFT, Some((90, 0)), 0),
    (MIDDLE, None, 0),
    (RIGHT, Some((90, 0)), 0),
    (OTHER_STYLE, None, 0),
    (WRONG_WAY, Some((414, 0)), 48),
    (STAIR, Some((396, 0)), 32),
    (LANDING, Some((18, 0)), 0),
];

fn check(tile: Option<Tile>, frame: Option<(i16, i16)>, shape: u8) -> bool {
    tile.is_some_and(|tile| {
        tile.block == frame.map(|_| 19) && tile.frame == frame && tile.flags[1] & 0x70 == shape
    })
}

pub(super) async fn run(addr: SocketAddr, password: Option<&str>) -> Result<()> {
    let (mut builder, _, _, _) = join(addr, password).await?;
    let (mut viewer, _, _, _) = join(addr, password).await?;
    for (position, frame_x) in [(LEFT, 90), (MIDDLE, 18), (RIGHT, 18)] {
        place(&mut builder, &mut viewer, position, 0, frame_x).await?;
    }
    let mut capture = Vec::new();
    let (late, _, _, _) = join_capturing(addr, password, &mut capture).await?;
    for (pos, frame_x) in [(LEFT, 36), (MIDDLE, 0), (RIGHT, 18)] {
        if !check(visible_tile(&capture, pos), Some((frame_x, 0)), 0) {
            return Err(format!("incorrect connected frame at {pos:?}").into());
        }
    }
    drop(late);
    recover(&mut viewer, &mut builder, MIDDLE, 94).await?;
    place(&mut builder, &mut viewer, OTHER_STYLE, 2, 90).await?;
    recover(&mut viewer, &mut builder, OTHER_STYLE, 632).await?;
    for position in [WRONG_WAY, [2231, 229], STAIR, LANDING] {
        place(&mut builder, &mut viewer, position, 0, 90).await?;
    }
    for (position, value, frame) in [(WRONG_WAY, 2, 414), (STAIR, 1, 396)] {
        send_edit(&mut builder, &mut viewer, 14, position, value, |tile| {
            check(Some(tile), Some((frame, 0)), ((value as u8) + 1) << 4)
        })
        .await?;
    }
    capture.clear();
    let (_late, _, _, _) = join_capturing(addr, password, &mut capture).await?;
    for (pos, frame, shape) in FINAL {
        let tile = visible_tile(&capture, pos);
        if !check(tile, frame, shape) {
            return Err(format!("late join saw incorrect platform at {pos:?}: {tile:?}").into());
        }
    }
    println!(
        "Verified platform placement across sections, correct recovered items, and saved stair and landing frames."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use terraria_world::World;
    use tokio::{
        net::TcpListener,
        sync::oneshot,
        time::{Duration, timeout},
    };

    #[tokio::test]
    async fn platforms_reframe_across_sections_and_survive_reload() -> Result<()> {
        let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("platforms.wld");
        world.save(&path)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let (send, receive) = oneshot::channel();
        let server = tokio::spawn(terraria_network::serve_with_save(
            listener,
            4.try_into()?,
            String::new(),
            Some(world),
            Some(path.clone()),
            async {
                let _ = receive.await;
            },
        ));
        timeout(Duration::from_secs(12), run(addr, None)).await??;
        send.send(()).unwrap();
        server.await??;
        let saved = World::load(path)?;
        for ([x, y], frame, shape) in FINAL {
            assert!(check(Some(saved.tile(x as u32, y as u32)?), frame, shape));
        }
        Ok(())
    }
}
