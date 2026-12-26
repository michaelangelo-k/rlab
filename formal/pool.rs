//! Finite instance of the resource transition relation in README.md.
//! Each ticket denotes one acquisition. A retry uses a fresh ticket.

pub const TICKETS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Discipline {
    Fifo,
    Lifo,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Phase {
    Fresh,
    Waiting,
    Holding,
    Expired,
    Returned,
    Rejected,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Pool {
    pub owner: Vec<Option<usize>>,
    pub waiting: Vec<usize>,
    pub phase: [Phase; TICKETS],
}

#[derive(Clone, Copy, Debug)]
pub enum Input {
    Acquire(usize),
    // Bits denote ticket IDs. A callback can be stale.
    Tick { expired: u8, completed: u8 },
}

impl Pool {
    pub fn empty(capacity: usize) -> Self {
        Self {
            owner: vec![None; capacity],
            waiting: vec![],
            phase: [Phase::Fresh; TICKETS],
        }
    }

    pub fn step(&self, input: Input, bound: usize, order: Discipline) -> Self {
        use Phase::*;
        let mut next = self.clone();
        match input {
            Input::Acquire(i) if self.phase[i] == Fresh => {
                next.phase[i] = if let Some(slot) = next.owner.iter_mut().find(|s| s.is_none()) {
                    *slot = Some(i);
                    Holding
                } else if next.waiting.len() < bound {
                    next.waiting.push(i);
                    Waiting
                } else {
                    Rejected
                };
            }
            Input::Acquire(_) => {}
            Input::Tick { expired, completed } => {
                for (i, phase) in next.phase.iter_mut().enumerate() {
                    if expired & (1 << i) != 0 && matches!(phase, Waiting | Holding) {
                        *phase = Expired;
                    } else if completed & (1 << i) != 0 && *phase == Holding {
                        *phase = Returned;
                    }
                }
                next.waiting.retain(|&i| next.phase[i] == Waiting);
                for slot in &mut next.owner {
                    if slot.is_some_and(|i| next.phase[i] != Holding) {
                        *slot = None;
                    }
                    if slot.is_none() && !next.waiting.is_empty() {
                        let pos = match order {
                            Discipline::Fifo => 0,
                            Discipline::Lifo => next.waiting.len() - 1,
                        };
                        let i = next.waiting.remove(pos);
                        next.phase[i] = Holding;
                        *slot = Some(i);
                    }
                }
            }
        }
        next
    }
}
