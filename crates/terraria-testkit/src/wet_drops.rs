//! Compare settled item displacement in water, honey and a shallow pool.
use super::{
    Result,
    drop_motion::spawn_at,
    peers::{join, join_capturing, observe},
    resources::next,
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path, time::Duration};
use terraria_network::write_packet;
use terraria_protocol::Packet;
use terraria_world::{Liquid, Tile, World};

const FLOOR: i16 = 230;

struct Pool {
    left: i16,
    liquid: Liquid,
    amount: u8,
    launch_row: i16,
    distance: f32,
}

const POOLS: [Pool; 3] = [
    Pool {
        left: 2040,
        liquid: Liquid::Water,
        amount: 255,
        launch_row: 227,
        distance: 19.03,
    },
    Pool {
        left: 2052,
        liquid: Liquid::Honey,
        amount: 255,
        launch_row: 227,
        distance: 10.02,
    },
    Pool {
        left: 2064,
        liquid: Liquid::Water,
        amount: 64,
        launch_row: 229,
        distance: 36.06,
    },
];

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut edits = BTreeMap::new();
    for Pool {
        left,
        liquid,
        amount,
        ..
    } in POOLS
    {
        for x in left - 1..=left + 7 {
            for y in FLOOR - 6..=FLOOR {
                let wall = x == left - 1 || x == left + 7 || y == FLOOR;
                let liquid_start = if amount == 255 { FLOOR - 4 } else { FLOOR - 1 };
                edits.insert(
                    [x, y],
                    Tile {
                        block: wall.then_some(1),
                        liquid: (!wall && y >= liquid_start).then_some((liquid, amount)),
                        ..Tile::default()
                    },
                );
            }
        }
    }
    Ok(world.with_edits(&edits, &BTreeMap::new())?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "wet.wld")
}

pub(super) async fn run(
    address: SocketAddr,
    password: Option<&str>,
    check_corrections: bool,
) -> Result<()> {
    let (mut owner, _, _, _) = join(address, password).await?;
    let (mut observer, _, _, _) = join(address, password).await?;
    let mut expected = Vec::new();
    for pool in POOLS {
        let start = [pool.left + 1, pool.launch_row].map(|n| f32::from(n) * 16.);
        let drop = spawn_at(&mut owner, start, 3, [2., 0.]).await?;
        expected.push((drop.slot, start, pool.distance));
    }
    tokio::time::sleep(Duration::from_millis(1250)).await;
    let mut snapshot = Vec::new();
    let (_late, _, _, _) = join_capturing(address, password, &mut snapshot).await?;
    let mut discrepancies = Vec::new();
    let mut settled = BTreeMap::new();
    for &(slot, start, expected_distance) in &expected {
        let drop = snapshot
            .iter()
            .rev()
            .find_map(|packet| match packet {
                Packet::DroppedItem(item) if item.slot == slot => Some(item),
                _ => None,
            })
            .ok_or_else(|| format!("late entrant did not receive drop {slot}"))?;
        let distance = drop.position[0] - start[0];
        settled.insert(slot, drop.position);
        if (distance - expected_distance).abs() > 0.03
            || drop.position[1] != f32::from(FLOOR - 1) * 16.
            || drop.velocity != [0.; 2]
        {
            discrepancies.push(format!(
                "slot {slot} traveled {distance:.4}px, expected {expected_distance:.4}px; {:?}",
                drop
            ));
        }
    }
    if !discrepancies.is_empty() {
        return Err(discrepancies.join("\n").into());
    }
    if check_corrections {
        while !settled.is_empty() {
            if let Packet::ItemPosition { slot, position } = next(&mut observer, 160).await?
                && settled.get(&slot) == Some(&position)
            {
                settled.remove(&slot);
            }
        }
    }
    let pickup = Packet::RemoveItem(expected[0].0);
    write_packet(&mut owner, &pickup).await?;
    observe(&mut observer, &pickup).await?;
    println!(
        "Verified settled throws in water and honey, movement through shallow water and pickup after settling."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{net::TcpListener, sync::oneshot, time::timeout};

    #[tokio::test]
    async fn players_share_settled_drops_and_pickups_in_liquid() -> Result<()> {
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
        timeout(Duration::from_secs(8), run(address, None, true)).await??;
        stop.send(())
            .map_err(|_| "server stopped before shutdown")?;
        server.await??;
        Ok(())
    }
}
