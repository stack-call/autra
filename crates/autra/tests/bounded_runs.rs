use std::time::Duration;

use async_trait::async_trait;
use autra::{Agent, RunEvent, RunOptions, RunStatus};
use autra_core::{CancelFlag, ModelCallSpec, ModelOutput, ToolCallRequest, ToolSpec};
use autra_harness::{EchoTool, FakeModel, ModelError, ModelProvider, Tool, ToolError};

fn call(id: &str, name: &str, arguments: &str) -> ToolCallRequest {
    ToolCallRequest {
        call_id: id.to_owned(),
        name: name.to_owned(),
        arguments: arguments.to_owned(),
    }
}

fn final_answer(text: &str) -> ModelOutput {
    ModelOutput {
        usage: None,
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
    }
}

fn tool_call(call: ToolCallRequest) -> ModelOutput {
    ModelOutput {
        usage: None,
        text: None,
        tool_calls: vec![call],
    }
}

fn event_names(events: &[RunEvent]) -> Vec<&'static str> {
    events
        .iter()
        .map(|event| match event {
            RunEvent::RunStarted { .. } => "RunStarted",
            RunEvent::ModelCallStarted { .. } => "ModelCallStarted",
            RunEvent::ModelDelta { .. } => "ModelDelta",
            RunEvent::ModelResult { .. } => "ModelResult",
            RunEvent::ModelUsage { .. } => "ModelUsage",
            RunEvent::ApprovalRequested { .. } => "ApprovalRequested",
            RunEvent::ApprovalDecided { .. } => "ApprovalDecided",
            RunEvent::ToolCallStarted { .. } => "ToolCallStarted",
            RunEvent::ToolResult { .. } => "ToolResult",
            RunEvent::RunCompleted { .. } => "RunCompleted",
            RunEvent::RunCancelled => "RunCancelled",
            RunEvent::RunFailed { .. } => "RunFailed",
            RunEvent::RunResumed { .. } => "RunResumed",
        })
        .collect()
}

#[tokio::test]
async fn cancellation_before_first_effect_skips_the_model_call() {
    let model = FakeModel::new(Vec::new());
    let agent = Agent::builder("cancel-first").model(model).build().unwrap();
    let options = RunOptions::default();
    options.cancel.cancel();
    let mut events = Vec::new();

    let outcome = agent
        .run_with_options("go", options, |event| events.push(event.clone()))
        .await
        .unwrap();

    assert_eq!(outcome.status(), RunStatus::Cancelled);
    assert_eq!(event_names(&events).last(), Some(&"RunCancelled"));
}

#[tokio::test]
async fn max_turns_fails_the_run() {
    let model = FakeModel::new(vec![tool_call(call("call-1", "echo", r#"{"text":"x"}"#))]);
    let agent = Agent::builder("max-turns")
        .model(model)
        .tool(EchoTool)
        .max_turns(1)
        .build()
        .unwrap();
    let mut events = Vec::new();

    let error = agent
        .run_with_options("go", RunOptions::default(), |event| {
            events.push(event.clone());
        })
        .await
        .unwrap_err();

    assert!(error.to_string().contains("max turns exceeded"));
    assert_eq!(event_names(&events).last(), Some(&"RunFailed"));
}

#[tokio::test]
async fn max_tool_calls_fails_before_executing_any_tool() {
    let model = FakeModel::new(vec![ModelOutput {
        usage: None,
        text: None,
        tool_calls: vec![
            call("call-1", "echo", r#"{"text":"one"}"#),
            call("call-2", "echo", r#"{"text":"two"}"#),
        ],
    }]);
    let agent = Agent::builder("max-tools")
        .model(model)
        .tool(EchoTool)
        .max_tool_calls(1)
        .build()
        .unwrap();
    let mut events = Vec::new();

    let error = agent
        .run_with_options("go", RunOptions::default(), |event| {
            events.push(event.clone());
        })
        .await
        .unwrap_err();

    assert!(error.to_string().contains("max tool calls exceeded"));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, RunEvent::ToolCallStarted { .. }))
    );
}

struct SlowModel;

#[async_trait]
impl ModelProvider for SlowModel {
    async fn complete(&self, _request: &ModelCallSpec) -> Result<ModelOutput, ModelError> {
        tokio::time::sleep(Duration::from_secs(5)).await;
        Ok(final_answer("too late"))
    }
}

#[tokio::test]
async fn model_timeout_fails_the_run() {
    let agent = Agent::builder("slow-model")
        .model(SlowModel)
        .build()
        .unwrap();
    let options = RunOptions {
        effect_timeout: Some(Duration::from_millis(10)),
        ..RunOptions::default()
    };
    let mut events = Vec::new();

    let error = agent
        .run_with_options("go", options, |event| events.push(event.clone()))
        .await
        .unwrap_err();

    assert!(error.to_string().contains("model call exceeded"));
    assert_eq!(event_names(&events).last(), Some(&"RunFailed"));
}

struct SlowTool;

#[async_trait]
impl Tool for SlowTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "slow".to_owned(),
            description: "Sleeps past the timeout.".to_owned(),
            input_schema: "{}".to_owned(),
        }
    }

    fn effect_class(&self) -> autra_core::EffectClass {
        autra_core::EffectClass::ReadOnly
    }

    async fn call(&self, _arguments: &str) -> Result<String, ToolError> {
        tokio::time::sleep(Duration::from_secs(5)).await;
        Ok("too late".to_owned())
    }
}

#[tokio::test]
async fn tool_timeout_becomes_an_error_outcome() {
    let model = FakeModel::new(vec![
        tool_call(call("call-1", "slow", "{}")),
        final_answer("recovered"),
    ]);
    let agent = Agent::builder("slow-tool")
        .model(model)
        .tool(SlowTool)
        .build()
        .unwrap();
    let options = RunOptions {
        effect_timeout: Some(Duration::from_millis(10)),
        ..RunOptions::default()
    };
    let mut events = Vec::new();

    let outcome = agent
        .run_with_options("go", options, |event| events.push(event.clone()))
        .await
        .unwrap();

    assert_eq!(outcome.status(), RunStatus::Completed);
    assert_eq!(outcome.answer(), Some("recovered"));
    let (content, is_error, outcome_unknown) = events
        .iter()
        .find_map(|event| match event {
            RunEvent::ToolResult {
                content,
                is_error,
                outcome_unknown,
                ..
            } => Some((content.clone(), *is_error, *outcome_unknown)),
            _ => None,
        })
        .unwrap();
    assert!(is_error);
    assert!(outcome_unknown);
    assert!(content.contains("timed out"));
}

#[tokio::test]
async fn run_options_timeout_overrides_builder_timeout() {
    let agent = Agent::builder("builder-timeout")
        .model(SlowModel)
        .effect_timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let options = RunOptions {
        effect_timeout: Some(Duration::from_millis(10)),
        ..RunOptions::default()
    };

    let error = agent
        .run_with_options("go", options, |_| {})
        .await
        .unwrap_err();

    assert!(error.to_string().contains("model call exceeded"));
}

#[tokio::test]
async fn default_max_turns_is_eight() {
    let model = FakeModel::new(
        (0..8).map(|index| tool_call(call(&format!("call-{index}"), "echo", r#"{"text":"x"}"#))),
    );
    let agent = Agent::builder("default-turns")
        .model(model)
        .tool(EchoTool)
        .max_tool_calls(100)
        .build()
        .unwrap();

    let error = agent.run("go").await.unwrap_err();

    assert!(error.to_string().contains("max turns exceeded"));
}

#[tokio::test]
async fn default_max_tool_calls_is_eight() {
    let model = FakeModel::new(vec![ModelOutput {
        usage: None,
        text: None,
        tool_calls: (0..9)
            .map(|index| call(&format!("call-{index}"), "echo", r#"{"text":"x"}"#))
            .collect(),
    }]);
    let agent = Agent::builder("default-tools")
        .model(model)
        .tool(EchoTool)
        .build()
        .unwrap();
    let mut events = Vec::new();

    let error = agent
        .run_with_options("go", RunOptions::default(), |event| {
            events.push(event.clone());
        })
        .await
        .unwrap_err();

    assert!(error.to_string().contains("max tool calls exceeded"));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, RunEvent::ToolCallStarted { .. }))
    );
}

#[tokio::test]
async fn builder_effect_timeout_applies_with_default_options() {
    let agent = Agent::builder("builder-timeout")
        .model(SlowModel)
        .effect_timeout(Duration::from_millis(10))
        .build()
        .unwrap();

    let error = agent.run("go").await.unwrap_err();

    assert!(error.to_string().contains("model call exceeded"));
}

struct CancellingModel {
    cancel: CancelFlag,
}

#[async_trait]
impl ModelProvider for CancellingModel {
    async fn complete(&self, _request: &ModelCallSpec) -> Result<ModelOutput, ModelError> {
        self.cancel.cancel();
        Ok(final_answer("finished"))
    }
}

#[tokio::test]
async fn cancel_during_final_model_call_completes_the_run() {
    let cancel = CancelFlag::new();
    let agent = Agent::builder("cancel-final")
        .model(CancellingModel {
            cancel: cancel.clone(),
        })
        .build()
        .unwrap();
    let options = RunOptions {
        cancel: cancel.clone(),
        ..RunOptions::default()
    };

    let outcome = agent.run_with_options("go", options, |_| {}).await.unwrap();

    assert_eq!(outcome.status(), RunStatus::Completed);
    assert_eq!(outcome.answer(), Some("finished"));
}

struct HangingModel;

#[async_trait]
impl ModelProvider for HangingModel {
    async fn complete(&self, _request: &ModelCallSpec) -> Result<ModelOutput, ModelError> {
        tokio::time::sleep(Duration::from_secs(30)).await;
        Ok(final_answer("too late"))
    }
}

#[tokio::test]
async fn cancelling_interrupts_an_in_flight_model_call() {
    let cancel = CancelFlag::new();
    let agent = Agent::builder("cancel-model")
        .model(HangingModel)
        .build()
        .unwrap();
    let options = RunOptions {
        cancel: cancel.clone(),
        ..RunOptions::default()
    };
    let cancel_task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.cancel();
    });
    let started = std::time::Instant::now();

    let outcome = agent.run_with_options("go", options, |_| {}).await.unwrap();
    cancel_task.await.unwrap();

    assert_eq!(outcome.status(), RunStatus::Cancelled);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "cancellation must not wait for the model timeout"
    );
}

#[derive(Clone)]
struct AdmissionModel {
    started: std::sync::Arc<tokio::sync::Notify>,
    release: std::sync::Arc<tokio::sync::Notify>,
}

#[async_trait]
impl ModelProvider for AdmissionModel {
    async fn complete(&self, _: &ModelCallSpec) -> Result<ModelOutput, ModelError> {
        self.started.notify_one();
        self.release.notified().await;
        Ok(final_answer("done"))
    }
}

#[tokio::test]
async fn run_admission_rejects_new_resumed_and_child_runs_and_releases_on_drop() {
    use autra::{MemoryJournal, RunError};
    use autra_core::RunId;
    use std::sync::Arc;
    use tokio::sync::Notify;

    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let agent = Arc::new(
        Agent::builder("admission")
            .model(AdmissionModel {
                started: started.clone(),
                release: release.clone(),
            })
            .journal(MemoryJournal::new())
            .run_admission_limit(1)
            .build()
            .unwrap(),
    );
    let running = {
        let agent = agent.clone();
        tokio::spawn(async move { agent.run("first").await })
    };
    started.notified().await;
    assert!(matches!(
        agent.run("second").await,
        Err(RunError::Overloaded { capacity: 1 })
    ));
    assert!(matches!(
        agent.resume(&RunId::new("missing")).await,
        Err(RunError::Overloaded { capacity: 1 })
    ));
    assert!(matches!(
        agent
            .run_as_child(RunId::new("parent"), CancelFlag::new(), "child")
            .await,
        Err(RunError::Overloaded { capacity: 1 })
    ));
    running.abort();
    assert!(running.await.is_err());
    let next = {
        let agent = agent.clone();
        tokio::spawn(async move { agent.run("after abort").await })
    };
    started.notified().await;
    release.notify_one();
    assert!(next.await.unwrap().is_ok());
}

#[tokio::test]
async fn zero_run_admission_limit_rejects_without_starting_a_run() {
    use autra::RunError;
    let agent = Agent::builder("closed")
        .model(FakeModel::new(Vec::new()))
        .run_admission_limit(0)
        .build()
        .unwrap();
    let mut events = Vec::new();
    let result = agent
        .run_with_options("go", RunOptions::default(), |event| {
            events.push(event.clone())
        })
        .await;
    assert!(matches!(result, Err(RunError::Overloaded { capacity: 0 })));
    assert!(events.is_empty());
}
