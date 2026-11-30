//! Projectile relay, ownership and late world-entry checks.
use super::{
    Result,
    peers::{join, join_capturing, observe},
};
use std::{net::SocketAddr, time::Duration};
use terraria_network::{read_frame, write_packet};
use terraria_protocol::{
    Equipment, Packet, ProjectileKey, ProjectileRemove, ProjectileSync, Vitals,
};
use tokio::net::TcpStream;

pub(super) async fn run(addr: SocketAddr, password: Option<&str>) -> Result<()> {
    let (mut owner, player, spawn, _) = join(addr, password).await?;
    let (mut observer, other, _, _) = join(addr, password).await?;
    observe(
        &mut owner,
        &Packet::PlayerActive {
            player: other,
            active: true,
        },
    )
    .await?;
    for (index, kind) in [1, 14].into_iter().enumerate() {
        let position = [f32::from(spawn[0]) * 16., 2000.];
        let mut shot = ProjectileSync {
            key: ProjectileKey {
                spawner: player,
                index: index as u16,
                generation: 2,
            },
            position,
            velocity: [8., 0.],
            kind,
            ai: [Some(1.25), Some(2.25), Some(0.5)],
            banner: Some(1),
            damage: Some(7),
            knockback: Some(1.5),
            original_damage: Some(8),
        };
        write_packet(&mut owner, &Packet::ProjectileSync(shot)).await?;
        observe(&mut observer, &Packet::ProjectileSync(shot)).await?;
        shot.position[0] += 4.;
        write_packet(&mut owner, &Packet::ProjectileSync(shot)).await?;
        observe(&mut observer, &Packet::ProjectileSync(shot)).await?;
        let remove = Packet::ProjectileRemove(ProjectileRemove {
            key: shot.key,
            position: shot.position,
        });

        // The observer attempts removal. Its next valid update is an ordering marker.
        let marker = Packet::Life(Vitals {
            player: other,
            current: 90 - index as i16,
            maximum: 100,
        });
        write_packet(&mut observer, &remove).await?;
        write_packet(&mut observer, &marker).await?;
        loop {
            let frame = read_frame(&mut owner)
                .await?
                .ok_or("EOF during projectile ownership check")?;
            match frame.id {
                2 => return Err("owner disconnected during projectile probe".into()),
                29 if Packet::decode(&frame)? == remove => {
                    return Err("observer removed another player's projectile".into());
                }
                16 if Packet::decode(&frame)? == marker => break,
                _ => {}
            }
        }
        write_packet(&mut owner, &remove).await?;
        observe(&mut observer, &remove).await?;
    }
    late_entry(addr, password, &mut owner, &mut observer, player, spawn).await?;
    println!(
        "Verified projectile updates, owner removals, rejection of cross-player removal and late-entry hook and bobber snapshots."
    );
    Ok(())
}

async fn late_entry(
    addr: SocketAddr,
    password: Option<&str>,
    owner: &mut TcpStream,
    observer: &mut TcpStream,
    player: u8,
    spawn: [i16; 2],
) -> Result<()> {
    let fishing_pole = Packet::Equipment(Equipment {
        player,
        slot: 0,
        stack: 1,
        prefix: 0,
        item: 2289,
        flags: 0,
    });
    write_packet(owner, &fishing_pole).await?;
    observe(observer, &fishing_pole).await?;
    let position = [
        f32::from(spawn[0]) * 16. + 32.,
        f32::from(spawn[1]) * 16. - 96.,
    ];
    let shots = [14, 13, 360].map(|kind| ProjectileSync {
        key: ProjectileKey {
            spawner: player,
            index: kind as u16,
            generation: 5,
        },
        position,
        velocity: [0.; 2],
        kind,
        ai: [None; 3],
        banner: None,
        damage: None,
        knockback: None,
        original_damage: None,
    });
    for shot in shots {
        let update = Packet::ProjectileSync(shot);
        write_packet(owner, &update).await?;
        observe(observer, &update).await?;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;

    let mut first_entry = Vec::new();
    let (_late, _, _, _) = join_capturing(addr, password, &mut first_entry).await?;
    check_snapshot(&first_entry, &shots, [&[13, 360], &[13, 14, 360]])?;
    let hook = shots[1];
    let remove = Packet::ProjectileRemove(ProjectileRemove {
        key: hook.key,
        position,
    });
    write_packet(owner, &remove).await?;
    observe(observer, &remove).await?;

    let mut second_entry = Vec::new();
    let (_later, _, _, _) = join_capturing(addr, password, &mut second_entry).await?;
    check_snapshot(&second_entry, &shots, [&[360], &[14, 360]])?;
    Ok(())
}

fn check_snapshot(log: &[Packet], shots: &[ProjectileSync], expected: [&[i16]; 2]) -> Result<()> {
    let invite = log
        .iter()
        .position(|packet| *packet == Packet::SpawnAllowed)
        .ok_or("missing spawn invitation")?;
    // Positions, velocity and AI can advance while the official server streams terrain.
    for (packets, expected) in [&log[..invite], &log[invite + 1..]]
        .into_iter()
        .zip(expected)
    {
        let observed = packets
            .iter()
            .filter_map(|packet| match packet {
                Packet::ProjectileSync(shot) if shots.iter().any(|known| known.key == shot.key) => {
                    Some(shot.kind)
                }
                _ => None,
            })
            .collect::<std::collections::BTreeSet<_>>();
        if !observed.iter().copied().eq(expected.iter().copied()) {
            return Err(format!(
                "expected late-entry projectile types {expected:?}, got {observed:?}"
            )
            .into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use terraria_protocol::{GREETING, Spawn};
    use tokio::{net::TcpListener, sync::oneshot, time::timeout};

    async fn generation_cleanup(address: SocketAddr) -> Result<()> {
        let (mut owner, slot, _, _) = join(address, None).await?;
        let (mut observer, _, _, _) = join(address, None).await?;
        let mut shot = ProjectileSync {
            key: ProjectileKey {
                spawner: slot,
                index: 5,
                generation: 16383,
            },
            position: [33518., 3670.],
            velocity: [8., 0.],
            kind: 1,
            ai: [None; 3],
            banner: None,
            damage: None,
            knockback: None,
            original_damage: None,
        };
        write_packet(&mut owner, &Packet::ProjectileSync(shot)).await?;
        observe(&mut observer, &Packet::ProjectileSync(shot)).await?;
        let old = Packet::ProjectileRemove(ProjectileRemove {
            key: shot.key,
            position: shot.position,
        });
        shot.key.generation = 0;
        shot.position[1] += 16.;
        write_packet(&mut owner, &Packet::ProjectileSync(shot)).await?;
        observe(&mut observer, &old).await?;
        observe(&mut observer, &Packet::ProjectileSync(shot)).await?;
        write_packet(&mut owner, &old).await?;
        observe(&mut observer, &old).await?;
        drop(owner);
        observe(
            &mut observer,
            &Packet::ProjectileRemove(ProjectileRemove {
                key: shot.key,
                position: shot.position,
            }),
        )
        .await?;
        observe(
            &mut observer,
            &Packet::PlayerActive {
                player: slot,
                active: false,
            },
        )
        .await
    }

    async fn replace_during_join(address: SocketAddr) -> Result<()> {
        let (mut owner, slot, _, _) = join(address, None).await?;
        let (mut observer, _, _, _) = join(address, None).await?;
        let early = ProjectileSync {
            key: ProjectileKey {
                spawner: slot,
                index: 11,
                generation: 2,
            },
            position: [33518., 3670.],
            velocity: [0.; 2],
            kind: 13,
            ai: [None; 3],
            banner: None,
            damage: None,
            knockback: None,
            original_damage: None,
        };
        write_packet(&mut owner, &Packet::ProjectileSync(early)).await?;
        observe(&mut observer, &Packet::ProjectileSync(early)).await?;

        // Keep the entrant between its two snapshots while the projectile slot is reused.
        let mut entrant = TcpStream::connect(address).await?;
        write_packet(&mut entrant, &Packet::Hello(GREETING.into())).await?;
        let Packet::AssignSlot { player, .. } =
            crate::receive(&mut entrant, &mut Vec::new()).await?
        else {
            return Err("entrant was not assigned a slot".into());
        };
        crate::upload(&mut entrant, player).await?;
        write_packet(&mut entrant, &Packet::RequestWorld).await?;
        write_packet(
            &mut entrant,
            &Packet::RequestSections {
                spawn: [-1; 2],
                team: 0,
            },
        )
        .await?;
        observe(&mut entrant, &Packet::ProjectileSync(early)).await?;
        observe(&mut entrant, &Packet::SpawnAllowed).await?;

        let mut current = early;
        current.key.generation += 1;
        write_packet(&mut owner, &Packet::ProjectileSync(current)).await?;
        observe(&mut observer, &Packet::ProjectileSync(current)).await?;
        write_packet(
            &mut entrant,
            &Packet::Spawn(Spawn {
                player,
                point: [-1; 2],
                respawn_timer: 0,
                deaths: [0; 2],
                team: 0,
                context: 1,
            }),
        )
        .await?;
        observe(
            &mut entrant,
            &Packet::ProjectileRemove(ProjectileRemove {
                key: early.key,
                position: early.position,
            }),
        )
        .await?;
        observe(&mut entrant, &Packet::ProjectileSync(current)).await?;
        observe(&mut entrant, &Packet::FinishedConnecting).await
    }

    #[tokio::test]
    async fn projectile_packets_follow_the_owner() -> Result<()> {
        let world = terraria_world::World::parse(
            include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec(),
        )?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let (stop, end) = oneshot::channel();
        let server = tokio::spawn(terraria_network::serve(
            listener,
            4.try_into()?,
            String::new(),
            Some(world),
            async {
                let _ = end.await;
            },
        ));
        timeout(Duration::from_secs(8), run(address, None)).await??;
        timeout(Duration::from_secs(8), generation_cleanup(address)).await??;
        timeout(Duration::from_secs(8), replace_during_join(address)).await??;
        stop.send(()).unwrap();
        server.await??;
        Ok(())
    }
}
