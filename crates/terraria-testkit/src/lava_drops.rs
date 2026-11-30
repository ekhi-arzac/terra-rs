//! Observe lava destruction and surviving drops outside automatic pickup range.
use super::{
    Result,
    drop_motion::spawn_item,
    peers::{join, join_capturing, observe},
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path, time::Duration};
use terraria_network::write_packet;
use terraria_protocol::{DroppedItem, NEW_ITEM, Packet};
use terraria_world::{Liquid, Tile, World};
use tokio::{net::TcpStream, time::timeout};

const FLOOR: i16 = 230;

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut edits = BTreeMap::new();
    for (left, width, depth, amount) in [(1650, 18, 4, 255), (1671, 7, 1, 64)] {
        for x in left - 1..=left + width {
            for y in FLOOR - 6..=FLOOR {
                let wall = x == left - 1 || x == left + width || y == FLOOR;
                edits.insert(
                    [x, y],
                    Tile {
                        block: wall.then_some(1),
                        liquid: (!wall && y >= FLOOR - depth).then_some((Liquid::Lava, amount)),
                        ..Tile::default()
                    },
                );
            }
        }
    }
    Ok(world.with_edits(&edits, &BTreeMap::new())?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "lava.wld")
}

async fn spawn(
    socket: &mut TcpStream,
    item: i16,
    column: i16,
    row: i16,
    speed: f32,
    reserve: bool,
) -> Result<DroppedItem> {
    spawn_item(
        socket,
        DroppedItem {
            slot: NEW_ITEM,
            item,
            stack: 1,
            prefix: 0,
            ownership: u8::from(reserve),
            position: [column, row].map(|tile| f32::from(tile) * 16.),
            velocity: [speed, 0.],
            shimmer: None,
            enemy_delay: None,
        },
    )
    .await
}

pub(super) async fn run(address: SocketAddr, password: Option<&str>) -> Result<()> {
    let (mut owner, player, _, _) = join(address, password).await?;
    let (mut observer, _, _, _) = join(address, password).await?;
    let obsidian = spawn(&mut owner, 173, 1661, 227, 2., false).await?;
    let shallow = spawn(&mut owner, 3, 1672, 229, 2., false).await?;
    // The stone and dirt start above the pool and burn after falling into it.
    let stone = spawn(&mut owner, 3, 1651, 224, 0., false).await?;
    let dirt = spawn(&mut owner, 2, 1654, 224, 0., false).await?;
    observe(&mut observer, &Packet::RemoveItem(stone.slot)).await?;
    observe(&mut observer, &Packet::RemoveItem(dirt.slot)).await?;
    tokio::time::sleep(Duration::from_millis(1150)).await;

    let wood = spawn(&mut owner, 9, 1657, 229, 0., true).await?;
    let mut before = Vec::new();
    let (mut late, _, _, _) = join_capturing(address, password, &mut before).await?;
    if !before.iter().any(|packet| matches!(packet, Packet::ItemOwner(owner) if owner.slot == wood.slot && owner.player == player)) {
        return Err("the entrant missed the protected wood reservation".into());
    }
    if before.iter().any(|packet| matches!(packet, Packet::DroppedItem(item) if [stone.slot, dirt.slot].contains(&item.slot) && [2,3].contains(&item.item))) {
        return Err("a burned stack appeared in the late entrant's snapshot".into());
    }
    for (expected, distance) in [(obsidian, 19.03), (shallow, 36.06), (wood, 0.)] {
        let item = before
            .iter()
            .rev()
            .find_map(|packet| match packet {
                Packet::DroppedItem(item) if item.slot == expected.slot => Some(item),
                _ => None,
            })
            .ok_or_else(|| format!("entrant missed surviving slot {}", expected.slot))?;
        if item.item != expected.item
            || (item.position[0] - expected.position[0] - distance).abs() > 0.03
            || item.position[1] != f32::from(FLOOR - 1) * 16.
            || item.velocity != [0.; 2]
        {
            return Err(
                format!("unexpected surviving drop {item:?}; expected travel {distance}").into(),
            );
        }
    }

    write_packet(
        &mut owner,
        &Packet::ReleaseItem {
            slot: wood.slot,
            force: true,
        },
    )
    .await?;
    let remove = Packet::RemoveItem(wood.slot);
    observe(&mut observer, &remove).await?;
    observe(&mut late, &remove).await?;
    for ore in [11, 12, 13, 14, 699, 700, 701, 702] {
        let drop = spawn(&mut owner, ore, 1651, 227, 0., false).await?;
        timeout(
            Duration::from_secs(2),
            observe(&mut observer, &Packet::RemoveItem(drop.slot)),
        )
        .await
        .map_err(|_| format!("ore {ore} survived deep lava"))??;
    }
    println!(
        "Verified lava destruction on contact and after release, and settled motion for obsidian and shallow-lava stone."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{net::TcpListener, sync::oneshot};

    #[tokio::test]
    async fn players_share_lava_removals_and_surviving_drops() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let (stop, closed) = oneshot::channel();
        let server = tokio::spawn(terraria_network::serve(
            listener,
            3.try_into()?,
            String::new(),
            Some(fixture()?),
            async {
                let _ = closed.await;
            },
        ));
        timeout(Duration::from_secs(10), run(address, None)).await??;
        stop.send(())
            .map_err(|_| "server stopped before shutdown")?;
        server.await??;
        Ok(())
    }
}
