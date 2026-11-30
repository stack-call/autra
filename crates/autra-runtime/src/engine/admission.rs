//! Fail-fast admission for active local Runs. A permit follows the driving
//! future, so completion, errors and future cancellation all release capacity.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use autra_execution::RunError;

pub(super) struct RunAdmission {
    active: AtomicUsize,
    limit: usize,
}

impl RunAdmission {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            active: AtomicUsize::new(0),
            limit,
        }
    }

    pub(super) fn try_acquire(self: &Arc<Self>) -> Result<RunPermit, RunError> {
        let mut active = self.active.load(Ordering::Acquire);
        loop {
            if active >= self.limit {
                return Err(RunError::Overloaded {
                    capacity: self.limit,
                });
            }
            match self.active.compare_exchange_weak(
                active,
                active + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(current) => active = current,
            }
        }
        Ok(RunPermit { gate: self.clone() })
    }
}

pub(super) struct RunPermit {
    gate: Arc<RunAdmission>,
}

impl Drop for RunPermit {
    fn drop(&mut self) {
        self.gate.active.fetch_sub(1, Ordering::AcqRel);
    }
}
