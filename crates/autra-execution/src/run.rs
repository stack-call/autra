//! Public run lifecycle and event types.

use std::sync::Arc;
use std::time::Duration;

use autra_core::{
    AgentPhase, AgentState, BudgetSnapshot, CancelFlag, EffectRecord, RunId, SessionId, StepError,
    ToolCallRequest, TurnId,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::approval::Approver;
use crate::model::ModelError;

#[derive(Debug, Error)]
pub enum RunError {
    #[error("step error: {0}")]
    Step(#[from] StepError),
    #[error("model error: {0}")]
    Model(#[from] ModelError),
    #[error("run failed: {0}")]
    Failed(String),
    #[error("run admission limit reached (capacity: {capacity})")]
    Overloaded { capacity: usize },
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("journal error: {0}")]
    Journal(String),
    #[error("session store error: {0}")]
    Session(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunStatus {
    Completed,
    Cancelled,
}

/// Summary of one background recovery pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    pub scanned: usize,
    pub resumed: usize,
    pub failed: usize,
    /// Runs skipped because another live executor owns them.
    pub skipped: usize,
}

#[derive(Clone, Default)]
pub struct RunOptions {
    pub cancel: CancelFlag,
    pub effect_timeout: Option<Duration>,
    pub max_parallel_tool_calls: Option<u32>,
    pub approver: Option<Arc<dyn Approver>>,
    pub session_id: Option<SessionId>,
    pub turn_id: Option<TurnId>,
}

#[derive(Clone, Debug)]
pub enum RunEvent {
    RunStarted {
        run_id: RunId,
    },
    RunResumed {
        run_id: RunId,
    },
    ModelCallStarted {
        turn: u32,
    },
    ModelDelta {
        text: String,
    },
    ModelResult {
        text: Option<String>,
        tool_calls: Vec<ToolCallRequest>,
    },
    ModelUsage {
        prompt_tokens: u64,
        completion_tokens: u64,
        total_tokens: u64,
    },
    ApprovalRequested {
        call_id: String,
        tool_name: String,
        argument_digest: String,
    },
    ApprovalDecided {
        call_id: String,
        approved: bool,
    },
    ToolCallStarted {
        call_id: String,
        name: String,
    },
    ToolResult {
        call_id: String,
        name: String,
        is_error: bool,
        outcome_unknown: bool,
        content: String,
    },
    RunCompleted {
        answer: Option<String>,
    },
    RunCancelled,
    RunFailed {
        message: String,
    },
}

/// A point-in-time view of a Run for clients that cannot hold the state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSnapshot {
    pub run_id: RunId,
    pub parent_run_id: Option<RunId>,
    pub phase: AgentPhase,
    pub budget: BudgetSnapshot,
    pub final_answer: Option<String>,
    pub last_error: Option<String>,
    pub last_event_seq: u64,
    pub effect_count: usize,
}

impl RunSnapshot {
    pub fn from_state(state: &AgentState, last_event_seq: u64, effect_count: usize) -> Self {
        Self {
            run_id: state.run_id.clone(),
            parent_run_id: state.parent_run_id.clone(),
            phase: state.phase.clone(),
            budget: state.budget.clone(),
            final_answer: state.final_answer.clone(),
            last_error: state.last_error.clone(),
            last_event_seq,
            effect_count,
        }
    }
}

#[derive(Clone, Debug)]
pub struct RunOutcome {
    state: AgentState,
    effects: Vec<EffectRecord>,
}

impl RunOutcome {
    pub fn new(state: AgentState, effects: Vec<EffectRecord>) -> Self {
        Self { state, effects }
    }

    pub fn state(&self) -> &AgentState {
        &self.state
    }

    pub fn effects(&self) -> &[EffectRecord] {
        &self.effects
    }

    pub fn answer(&self) -> Option<&str> {
        self.state.final_answer.as_deref()
    }

    pub fn status(&self) -> RunStatus {
        match self.state.phase {
            AgentPhase::Completed => RunStatus::Completed,
            AgentPhase::Cancelled => RunStatus::Cancelled,
            ref phase => panic!("RunOutcome only exists for Completed or Cancelled, got {phase:?}"),
        }
    }

    pub fn turns_used(&self) -> u32 {
        self.state.budget.turns_used
    }

    pub fn tool_calls_used(&self) -> u32 {
        self.state.budget.tool_calls_used
    }
}
