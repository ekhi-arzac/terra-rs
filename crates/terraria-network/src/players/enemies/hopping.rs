//! Grounded hop cycle for naturally spawned Classic Blue and Green Slimes.
use terraria_protocol::NpcSync;

enum Jump {
    First,
    Second,
    High,
}

pub(super) struct Hops {
    next: Jump,
    remaining: u16,
    launch_x: Option<f32>,
    turn_lock: u16,
}

impl Default for Hops {
    fn default() -> Self {
        Self {
            next: Jump::First,
            remaining: 100,
            launch_x: None,
            turn_lock: 0,
        }
    }
}

impl Hops {
    pub(super) fn tick(
        &mut self,
        npc: &mut NpcSync,
        grounded: bool,
        aggressive: bool,
        nearest: Option<(u8, bool)>,
    ) -> bool {
        self.turn_lock = self.turn_lock.saturating_sub(1);
        if !grounded {
            self.steer_in_air(npc);
            return false;
        }
        if let Some(x) = self.launch_x.take()
            && (npc.position[0] - x).abs() < 0.5
        {
            npc.right = !npc.right;
            self.turn_lock = 200;
        }
        self.remaining = self
            .remaining
            .saturating_sub(if aggressive { 2 } else { 1 });
        if self.remaining != 0 {
            return false;
        }
        if aggressive
            && self.turn_lock == 0
            && let Some((player, right)) = nearest
        {
            npc.right = right;
            npc.target = u16::from(player);
        }
        let (next, pause, forward, rise) = match self.next {
            Jump::First => (Jump::Second, 120, 2., 6.),
            Jump::Second => (Jump::High, 120, 2., 6.),
            Jump::High => (Jump::First, 200, 3., 8.),
        };
        let direction = if npc.right { 1. } else { -1. };
        npc.velocity[0] += forward * direction;
        npc.velocity[1] = -rise;
        self.next = next;
        self.remaining = pause;
        self.launch_x = Some(npc.position[0]);
        true
    }

    fn steer_in_air(&self, npc: &mut NpcSync) {
        if npc.target >= 255 {
            return;
        }
        let direction = if npc.right { 1. } else { -1. };
        let forward = npc.velocity[0] * direction;
        if forward < -0.01 {
            npc.velocity[0] *= 0.93;
        } else if forward < 3. {
            npc.velocity[0] += 0.2 * direction;
        }
    }

    pub(super) fn snapshot(&self, npc: &mut NpcSync) {
        let threshold = match self.next {
            Jump::First => 0.,
            Jump::Second => -1000.,
            Jump::High => -2000.,
        };
        // The client uses these fields to predict the ground pause and jump phase.
        npc.ai[0] = Some(threshold - f32::from(self.remaining));
        npc.ai[2] = Some(f32::from(self.turn_lock.max(1)));
        npc.ai[3] = self.launch_x;
    }
}
