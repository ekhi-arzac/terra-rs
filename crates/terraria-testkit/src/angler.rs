//! Verify per-character quest status at entry and after a world save.
use super::{
    Result,
    peers::{join_named, observe},
    resources::next,
};
use std::{net::SocketAddr, path::Path};
use terraria_network::write_packet;
use terraria_protocol::Packet;
use terraria_world::{AnglerState, World, WorldClock};
use tokio::net::TcpStream;

const QUEST: u8 = 8;
const HARDMODE_QUEST: u8 = 12;

fn fixture(rotation: bool) -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut clock = WorldClock::from_world(world.metadata().time, &world.world_data()?);
    if rotation {
        clock.daytime = false;
        clock.time = 32_100.;
        clock.sundial = 0;
    }
    let angler = AnglerState {
        quest: if rotation { HARDMODE_QUEST } else { QUEST }.into(),
        completed: vec!["Angler B".into()],
    };
    Ok(world.checkpoint_with_state(
        &Default::default(),
        &Default::default(),
        &Default::default(),
        clock,
        Some(&angler),
    )?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture(false)?, directory, "angler.wld")
}

pub(super) fn prepare_rotation(directory: &Path) -> Result<()> {
    super::save_fixture(fixture(true)?, directory, "angler-rotation.wld")
}

async fn join(
    address: SocketAddr,
    password: Option<&str>,
    name: &str,
    quest: u8,
    completed: bool,
) -> Result<(TcpStream, u8)> {
    let mut log = Vec::new();
    let (socket, slot, _, _) = join_named(address, password, &mut log, Some(name)).await?;
    let received: Vec<_> = log
        .into_iter()
        .filter(|packet| matches!(packet, Packet::AnglerQuest { .. }))
        .collect();
    let expected = Packet::AnglerQuest { quest, completed };
    if received != [expected.clone()] {
        return Err(format!("expected {expected:?} for {name}, received {received:?}").into());
    }
    Ok((socket, slot))
}

pub(super) async fn run(address: SocketAddr, password: Option<&str>, saved: bool) -> Result<()> {
    let (mut reporter, first) = join(address, password, "Angler A", QUEST, saved).await?;
    let (mut observer, _) = join(address, password, "Angler B", QUEST, true).await?;
    if !saved {
        for _ in 0..2 {
            write_packet(&mut reporter, &Packet::AnglerQuestFinished).await?;
        }
        write_packet(&mut reporter, &Packet::Ping).await?;
        observe(&mut reporter, &Packet::Ping).await?;
        let (_other, _) = join(address, password, "Angler C", QUEST, false).await?;
        drop(reporter);
        observe(
            &mut observer,
            &Packet::PlayerActive {
                player: first,
                active: false,
            },
        )
        .await?;
        let (_reporter, _) = join(address, password, "Angler A", QUEST, true).await?;
    }
    println!("Each player received the current quest and their own completion state.");
    Ok(())
}

fn check_rotation(quest: u8) -> Result<()> {
    if quest >= 41
        || matches!(
            quest,
            4 | 7 | 12 | 13 | 15 | 18 | 21 | 23 | 30 | 33 | 34 | 35
        )
    {
        return Err(
            format!("quest {quest} is unavailable in the pre-Hardmode Crimson fixture").into(),
        );
    }
    Ok(())
}

pub(super) async fn rotate(address: SocketAddr, password: Option<&str>) -> Result<u8> {
    let (mut first, slot) = join(address, password, "Angler A", HARDMODE_QUEST, false).await?;
    let (mut second, _) = join(address, password, "Angler B", HARDMODE_QUEST, true).await?;
    write_packet(
        &mut first,
        &Packet::UseTimeDial {
            player: slot,
            dusk: false,
        },
    )
    .await?;
    let (a, b) = tokio::try_join!(next(&mut first, 74), next(&mut second, 74))?;
    let Packet::AnglerQuest {
        quest,
        completed: false,
    } = a
    else {
        return Err("dawn did not reset the first player's completion".into());
    };
    if a != b {
        return Err(
            format!("clients received different Angler states at dawn: {a:?}, {b:?}").into(),
        );
    }
    check_rotation(quest)?;
    let (_late, _) = join(address, password, "Angler C", quest, false).await?;
    println!("Both players and the late entrant saw quest {quest} with completion reset.");
    Ok(quest)
}

pub(super) fn check_save(path: &Path) -> Result<u8> {
    let state = World::load(path)?.join_state()?.angler;
    let quest = u8::try_from(state.quest)?;
    check_rotation(quest)?;
    if !state.completed.is_empty() {
        return Err("the checkpoint kept the previous day's Angler completions".into());
    }
    println!("Reloaded quest {quest} with no completed players.");
    Ok(quest)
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
    async fn quest_completion_is_idempotent_and_survives_checkpoint() -> Result<()> {
        let world = fixture(false)?;
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("angler.wld");
        world.save(&file)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let (stop, end) = oneshot::channel();
        let server = tokio::spawn(terraria_network::serve_with_save(
            listener,
            4.try_into()?,
            String::new(),
            Some(world),
            Some(file.clone()),
            async {
                let _ = end.await;
            },
        ));
        timeout(Duration::from_secs(10), run(address, None, false)).await??;
        stop.send(()).map_err(|_| "server stopped before save")?;
        server.await??;
        let state = World::load(&file)?.join_state()?.angler;
        assert_eq!(state.quest, i32::from(QUEST));
        assert_eq!(state.completed, ["Angler B", "Angler A"]);
        Ok(())
    }

    #[tokio::test]
    async fn dawn_rotates_the_shared_quest_and_persists_it() -> Result<()> {
        let world = fixture(true)?;
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("angler-rotation.wld");
        world.save(&file)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let (stop, end) = oneshot::channel();
        let server = tokio::spawn(terraria_network::serve_with_save(
            listener,
            4.try_into()?,
            String::new(),
            Some(world),
            Some(file.clone()),
            async {
                let _ = end.await;
            },
        ));
        let quest = timeout(Duration::from_secs(8), rotate(address, None)).await??;
        stop.send(()).map_err(|_| "server stopped before save")?;
        server.await??;
        assert_eq!(check_save(&file)?, quest);
        Ok(())
    }
}
