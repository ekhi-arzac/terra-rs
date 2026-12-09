//! Verify that rain loaded from a save ends for all players.
use super::{
    Result,
    clock::{initial, next_clock},
    peers::join_capturing,
};
use std::{net::SocketAddr, path::Path};
use terraria_world::{RainState, SavedWorldChanges, World, WorldClock};
use tokio::net::TcpStream;

const START: i32 = 10_000;
const DURATION: i32 = 240;

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    Ok(world.checkpoint_with_world_changes(
        &Default::default(),
        &Default::default(),
        &Default::default(),
        SavedWorldChanges {
            clock: Some(WorldClock {
                time: f64::from(START),
                daytime: true,
                ..WorldClock::default()
            }),
            rain: Some(RainState {
                raining: true,
                remaining: DURATION,
                intensity: 0.6,
            }),
            ..SavedWorldChanges::default()
        },
    )?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "rain.wld")
}

async fn observe_end(socket: &mut TcpStream) -> Result<i32> {
    loop {
        let state = next_clock(socket).await?;
        if state.rain == 0. {
            return Ok(state.time);
        }
    }
}

pub(super) async fn run(addr: SocketAddr, password: Option<&str>) -> Result<()> {
    let mut entry = Vec::new();
    let (mut first, _, _, _) = join_capturing(addr, password, &mut entry).await?;
    let start = initial(&entry)?;
    if start.time != START || start.rain != 0.6 {
        return Err(format!(
            "expected saved rain at {START}, saw {} at {}",
            start.rain, start.time
        )
        .into());
    }
    entry.clear();
    let (mut second, _, _, _) = join_capturing(addr, password, &mut entry).await?;
    if initial(&entry)?.rain <= 0. {
        return Err("rain ended before the second player joined".into());
    }
    let (a, b) = tokio::try_join!(observe_end(&mut first), observe_end(&mut second))?;
    let expected = START + DURATION - 1;
    if a != expected || b != expected {
        return Err(
            format!("expected a shared rain expiration at {expected}, saw {a} and {b}").into(),
        );
    }
    println!("Both players saw rain end at tick {a}.");
    entry.clear();
    let (_late, _, _, _) = join_capturing(addr, password, &mut entry).await?;
    if initial(&entry)?.rain != 0. {
        return Err("late player entered in the expired rain".into());
    }
    Ok(())
}

pub(super) fn check_save(path: &Path) -> Result<()> {
    let state = World::load(path)?.join_state()?;
    if state.rain != RainState::default() {
        return Err(format!("checkpoint retained expired rain: {:?}", state.rain).into());
    }
    println!("The saved header has a dry world and a cleared rain timer.");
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
    async fn saved_rain_expires_for_both_players_and_stays_dry_on_reload() -> Result<()> {
        let world = fixture()?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("rain.wld");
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
        stop.send(()).map_err(|_| "rain server stopped")?;
        server.await??;
        check_save(&path)
    }
}
