//! Place, share and recover each container family on a disposable world.
use super::{
    Result,
    entry::visible_tile,
    peers::{join, join_capturing, observe},
    resources::next,
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};
use terraria_network::write_packet;
use terraria_protocol::Packet;
use terraria_world::{Tile, World};
use tokio::net::TcpStream;

#[derive(Clone, Copy)]
struct Container {
    origin: [i16; 2],
    action: u8,
    block: u16,
    width: i16,
    style: i16,
    item: i16,
}

const CASES: [Container; 3] = [
    Container {
        origin: [2104, 232],
        action: 0,
        block: 21,
        width: 2,
        style: 3,
        item: 328,
    },
    Container {
        origin: [2112, 232],
        action: 4,
        block: 467,
        width: 2,
        style: 37,
        item: 6118,
    },
    Container {
        origin: [2199, 232],
        action: 2,
        block: 88,
        width: 3,
        style: 64,
        item: 6121,
    },
];

impl Container {
    fn cells(self) -> impl Iterator<Item = ([i16; 2], (i16, i16))> {
        (0..self.width).flat_map(move |dx| {
            (0..2).map(move |dy| {
                (
                    [self.origin[0] + dx, self.origin[1] + dy],
                    ((self.style * self.width + dx) * 18, dy * 18),
                )
            })
        })
    }

    fn anchor(self) -> [i16; 2] {
        [
            self.origin[0] + i16::from(self.width == 3),
            self.origin[1] + 1,
        ]
    }
}

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut tiles = BTreeMap::new();
    for case in CASES {
        for (position, _) in case.cells() {
            tiles.insert(position, Tile::default());
            tiles.insert(
                [position[0], case.origin[1] + 2],
                Tile {
                    block: Some(1),
                    ..Tile::default()
                },
            );
        }
    }
    Ok(world.with_edits(&tiles, &Default::default())?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "containers.wld")
}

fn change(action: u8, position: [i16; 2], style: i16, chest: i16) -> Packet {
    Packet::ChestUpdate {
        action,
        position,
        style,
        chest,
    }
}

async fn place(actor: &mut TcpStream, observer: &mut TcpStream, case: Container) -> Result<i16> {
    let position = case.anchor();
    let attempt = change(case.action, position, case.style, -1);
    write_packet(actor, &attempt).await?;
    let update = next(actor, 34).await?;
    let Packet::ChestUpdate { chest, .. } = update else {
        return Err("expected container placement".into());
    };
    if chest < 0 || update != change(case.action, position, case.style, chest) {
        return Err(format!("rejected or changed placement {attempt:?} with {update:?}").into());
    }
    observe(observer, &update).await?;
    Ok(chest)
}

fn stored(chest: i16, stack: i16) -> Packet {
    Packet::ChestItem {
        chest,
        slot: 5,
        stack,
        prefix: 0,
        item: if stack == 0 { 0 } else { 3 },
    }
}

pub(super) async fn run(address: SocketAddr, password: Option<&str>) -> Result<()> {
    let (mut actor, _, _, _) = join(address, password).await?;
    let (mut observer, _, _, _) = join(address, password).await?;
    let mut saved = Vec::new();
    for case in CASES {
        let id = place(&mut actor, &mut observer, case).await?;
        let hit = [case.origin[0] + case.width - 1, case.origin[1] + 1];
        write_packet(&mut actor, &change(case.action + 1, hit, 0, -1)).await?;
        let removed = change(case.action + 1, case.origin, 0, id);
        for socket in [&mut actor, &mut observer] {
            // The drop can be queued before or after the container removal.
            let mut changed = false;
            let mut recovered = false;
            while !(changed && recovered) {
                let frame = terraria_network::read_frame(socket)
                    .await?
                    .ok_or("EOF during container removal")?;
                match frame.id {
                    2 => return Err("disconnected while removing container".into()),
                    21 => {
                        recovered |= matches!(Packet::decode(&frame)?, Packet::DroppedItem(item)
                        if item.item == case.item && item.stack == 1)
                    }
                    34 => changed |= Packet::decode(&frame)? == removed,
                    _ => {}
                }
            }
        }
        let id = place(&mut actor, &mut observer, case).await?;
        write_packet(&mut actor, &Packet::RequestChest(case.origin)).await?;
        let open = next(&mut actor, 33).await?;
        if !matches!(open, Packet::ChestState { chest, .. } if chest == id) {
            return Err(format!("failed to open container {id}: {open:?}").into());
        }
        write_packet(&mut actor, &stored(id, 12)).await?;
        observe(&mut observer, &stored(id, 12)).await?;
        write_packet(
            &mut actor,
            &Packet::ChestState {
                chest: -1,
                position: [0; 2],
                name: Some(format!("Shared {}", case.block)),
            },
        )
        .await?;
        write_packet(&mut actor, &change(case.action + 1, hit, 0, -1)).await?;
        write_packet(
            &mut actor,
            &Packet::TileChange {
                action: 0,
                position: [hit[0], hit[1] + 1],
                value: 0,
                style: 0,
            },
        )
        .await?;
        saved.push((case, id));
    }
    // The ping orders the last rename before the new connection snapshots its sections.
    write_packet(&mut actor, &Packet::Ping).await?;
    observe(&mut actor, &Packet::Ping).await?;
    let mut log = Vec::new();
    let (_late, _, _, _) = join_capturing(address, password, &mut log).await?;
    for (case, id) in saved {
        for (pos, frame) in case.cells() {
            if !visible_tile(&log, pos)
                .is_some_and(|tile| (tile.block, tile.frame) == (Some(case.block), Some(frame)))
            {
                return Err(format!(
                    "incorrect late-entry tile at {pos:?}: {:?}",
                    visible_tile(&log, pos)
                )
                .into());
            }
        }
        let name = format!("Shared {}", case.block);
        if !log.iter().any(|packet| matches!(packet, Packet::TileSection(section) if section
            .chests.iter().any(|chest| chest.position == case.origin && chest.index == id && chest.text == name)))
        {
            return Err(format!("late join missed container {name}").into());
        }
        if !log.contains(&stored(id, 12)) {
            return Err(format!("late join missed the contents of {name}").into());
        }
        for dx in 0..case.width {
            let floor = [case.origin[0] + dx, case.origin[1] + 2];
            if !visible_tile(&log, floor).is_some_and(|tile| tile.block == Some(1)) {
                return Err(format!("late join missed the support at {floor:?}").into());
            }
        }
    }
    println!(
        "All three container families placed, opened, relayed contents, recovered the correct item, and reached a late join."
    );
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
    async fn styled_containers_and_dressers_share_state_and_survive_reload() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("containers.wld");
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
        timeout(Duration::from_secs(10), run(address, None)).await??;
        stop.send(()).map_err(|_| "server stopped before saving")?;
        server.await??;
        let saved = World::load(path)?;
        for case in CASES {
            let chest = saved
                .chests()
                .iter()
                .find(|chest| [chest.position.0, chest.position.1] == case.origin.map(i32::from))
                .expect("placed container in checkpoint");
            assert_eq!(chest.name, format!("Shared {}", case.block));
            assert_eq!((chest.items[0].slot, chest.items[0].stack), (5, 12));
            for ([x, y], frame) in case.cells() {
                let tile = saved.tile(x as u32, y as u32)?;
                assert_eq!((tile.block, tile.frame), (Some(case.block), Some(frame)));
            }
        }
        Ok(())
    }
}
