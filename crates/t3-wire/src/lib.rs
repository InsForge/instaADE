use serde_json::{Value, json};

pub const QUIET: std::time::Duration = std::time::Duration::from_secs(90);

pub fn exit_success(id: &Value, value: Value) -> Value {
    json!({"_tag": "Exit", "requestId": id, "exit": {"_tag": "Success", "value": value}})
}

pub fn exit_die(id: &Value, message: &str) -> Value {
    json!({"_tag": "Exit", "requestId": id, "exit": {"_tag": "Failure", "cause": [{"_tag": "Die", "defect": message}]}})
}

pub fn chunk(id: &Value, values: Vec<Value>) -> Value {
    json!({"_tag": "Chunk", "requestId": id, "values": values})
}

/// Effect RPC accepts one message or an array of them per frame.
pub fn messages(text: &str) -> serde_json::Result<Vec<Value>> {
    Ok(match serde_json::from_str::<Value>(text)? {
        Value::Array(items) => items,
        one => vec![one],
    })
}

/// The chats in `shell` with an agent at work: a run in flight, or background work T3 waits
/// on. A run stopped at a prompt only a person answers is not: nobody should pay while it
/// waits. (The rules of t3boat's watchdog, read from the shell only.)
pub fn working_threads(shell: &Value) -> usize {
    const LIVE: &[&str] = &["queued", "preparing", "starting", "running", "waiting"];
    let running = |t: &Value| {
        !t["activeRunId"].is_null()
            || !t["activityRunStatus"].is_null()
            || t["status"].as_str().is_some_and(|s| LIVE.contains(&s))
    };
    // T3 lists a watched pull request as a task, awaited only while its checks run.
    let holds = |task: &Value| {
        !(task["taskId"]
            .as_str()
            .is_some_and(|id| id.starts_with("pull-request-watch:"))
            && task["awaited"] != true)
    };
    shell["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| {
            t["pendingBackgroundTasks"]
                .as_array()
                .is_some_and(|tasks| tasks.iter().any(holds))
                || (running(t) && !waits_on_person(t))
        })
        .count()
}

/// The run stopped at a prompt only a person answers: an approval, or a question it cannot go
/// on past.
fn waits_on_person(thread: &Value) -> bool {
    let request = &thread["pendingRuntimeRequest"];
    if request.is_null() || request["blocking"] == false {
        return false;
    }
    if matches!(
        request["kind"].as_str(),
        Some("auth_refresh" | "dynamic_tool_call")
    ) {
        return false;
    }
    if request["userOnly"] == true {
        return false;
    }
    let delegated = thread["lineage"]["relationshipToParent"] == "subagent"
        || !thread["delegatedFrom"].is_null();
    !(delegated && request["kind"] == "user_input")
}
