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
        self.active
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |active| {
                (active < self.limit).then(|| active + 1)
            })
            .map_err(|_| RunError::Overloaded {
                capacity: self.limit,
            })?;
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
