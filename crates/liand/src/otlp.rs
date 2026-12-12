//! The OTLP/HTTP JSON subset only: no protobuf runtime, exporters, or network clients.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use axum::{extract::State, http::StatusCode, Json};
use lian_core::{now_ms, AgentTelemetry, TaskItem, TaskStatus};
use serde_json::{json, Value};

use crate::state::AppState;

type Attributes = BTreeMap<String, Value>;

pub async fn traces(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let Some(resources) = array(&body, "resourceSpans", "resource_spans") else {
        return invalid("resourceSpans must be an array");
    };
    let mut processed = 0;
    let mut updated = HashSet::new();
    for resource in resources {
        let inherited = attributes(resource.get("resource"));
        for scope in scopes(
            resource,
            "scopeSpans",
            "scope_spans",
            "instrumentationLibrarySpans",
        ) {
            let mut scope_attrs = inherited.clone();
            scope_attrs.extend(attributes(scope.get("scope")));
            for span in array(scope, "spans", "spans").unwrap_or(&[]) {
                processed += 1;
                let span_attrs = attributes(Some(span));
                // A resource's vendor/service does not make its HTTP/DB child spans GenAI.
                if !span_attrs
                    .keys()
                    .any(|key| key.starts_with("gen_ai.") || key == "task.id")
                {
                    continue;
                }
                let mut attrs = scope_attrs.clone();
                attrs.extend(span_attrs);
                // Exception events are a standard source of useful failure evidence.
                for event in array(span, "events", "events").unwrap_or(&[]) {
                    let event_attrs = attributes(Some(event));
                    for (key, value) in event_attrs {
                        if key.starts_with("exception.") || key == "error.type" {
                            attrs.insert(key, value);
                        }
                    }
                }
                let code = span.pointer("/status/code");
                if let Some(id) = field(span, "spanId", "span_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    attrs.insert("_otlp.span_id".into(), Value::String(clip(id, 64)));
                }
                let failed = code.is_some_and(|v| {
                    numeric(v) == Some(2.0) || v.as_str() == Some("STATUS_CODE_ERROR")
                }) || attrs.contains_key("error.type")
                    || attrs.contains_key("exception.message");
                let name = span
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("GenAI request");
                merge(&state, &attrs, name, failed, &mut updated);
            }
        }
    }
    (
        StatusCode::OK,
        Json(json!({"ok": true, "spans_processed": processed, "tasks_updated": updated.len()})),
    )
}

pub async fn metrics(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let Some(resources) = array(&body, "resourceMetrics", "resource_metrics") else {
        return invalid("resourceMetrics must be an array");
    };
    let mut processed = 0;
    // Fold input/output/cache metrics for one session before calculating context and cache ratio.
    let mut sessions: HashMap<String, Attributes> = HashMap::new();
    for resource in resources {
        let inherited = attributes(resource.get("resource"));
        for scope in scopes(
            resource,
            "scopeMetrics",
            "scope_metrics",
            "instrumentationLibraryMetrics",
        ) {
            let mut scope_attrs = inherited.clone();
            scope_attrs.extend(attributes(scope.get("scope")));
            for metric in array(scope, "metrics", "metrics").unwrap_or(&[]) {
                let name = metric.get("name").and_then(Value::as_str).unwrap_or("");
                if !name.starts_with("gen_ai.") {
                    continue;
                }
                for kind in [
                    "sum",
                    "gauge",
                    "histogram",
                    "exponentialHistogram",
                    "exponential_histogram",
                    "summary",
                ] {
                    let Some(data) = metric.get(kind) else {
                        continue;
                    };
                    for point in array(data, "dataPoints", "data_points").unwrap_or(&[]) {
                        processed += 1;
                        let mut attrs = scope_attrs.clone();
                        attrs.extend(attributes(Some(point)));
                        let value = field(point, "asDouble", "as_double")
                            .or_else(|| field(point, "asInt", "as_int"))
                            .or_else(|| point.get("sum"));
                        if let Some(value) = value {
                            let key = match name {
                                "gen_ai.client.token.usage" | "gen_ai.token.usage" => {
                                    match text(&attrs, &["gen_ai.token.type"]).as_deref() {
                                        Some("input") => Some("gen_ai.usage.input_tokens"),
                                        Some("output") => Some("gen_ai.usage.output_tokens"),
                                        Some("cache_read" | "cached_input") => {
                                            Some("gen_ai.usage.cache_read_input_tokens")
                                        }
                                        _ => None,
                                    }
                                }
                                "gen_ai.client.operation.cost" | "gen_ai.client.cost" => {
                                    Some("gen_ai.usage.cost")
                                }
                                "gen_ai.usage.input_tokens"
                                | "gen_ai.usage.output_tokens"
                                | "gen_ai.usage.cache_read_input_tokens"
                                | "gen_ai.usage.cost"
                                | "gen_ai.cost.usd"
                                | "gen_ai.context.used_tokens"
                                | "gen_ai.context.max_tokens" => Some(name),
                                _ => None,
                            };
                            if let Some(key) = key {
                                let delta = field(
                                    data,
                                    "aggregationTemporality",
                                    "aggregation_temporality",
                                )
                                .is_some_and(|v| {
                                    numeric(v) == Some(1.0)
                                        || v.as_str() == Some("AGGREGATION_TEMPORALITY_DELTA")
                                });
                                if delta && matches!(key, "gen_ai.usage.cost" | "gen_ai.cost.usd") {
                                    let Some(cost) = numeric(value).filter(|n| *n >= 0.0) else {
                                        return invalid(
                                            "DELTA cost must be a nonnegative finite number",
                                        );
                                    };
                                    let Some(end) = field(point, "timeUnixNano", "time_unix_nano")
                                        .filter(|v| numeric(v).is_some_and(|n| n > 0.0))
                                    else {
                                        return invalid("DELTA cost requires timeUnixNano for replay protection");
                                    };
                                    use sha2::{Digest, Sha256};
                                    let stream = serde_json::to_vec(&json!([
                                        name,
                                        attrs,
                                        field(point, "startTimeUnixNano", "start_time_unix_nano"),
                                        end
                                    ]))
                                    .unwrap();
                                    let id = format!("{:x}", Sha256::digest(stream));
                                    attrs.insert("_otlp.delta_costs".into(), json!([[id, cost]]));
                                } else {
                                    attrs.insert(key.into(), value.clone());
                                }
                            }
                        }
                        if attrs.keys().any(|key| key.starts_with("gen_ai."))
                            || attrs.contains_key("_otlp.delta_costs")
                        {
                            let (source, session) = identity(&attrs);
                            let target = sessions
                                .entry(format!("otlp:{source}:{session}"))
                                .or_default();
                            if let Some(deltas) = attrs.remove("_otlp.delta_costs") {
                                let accumulated = target
                                    .entry("_otlp.delta_costs".into())
                                    .or_insert_with(|| json!([]));
                                accumulated
                                    .as_array_mut()
                                    .unwrap()
                                    .extend(deltas.as_array().unwrap().iter().cloned());
                            }
                            target.extend(attrs);
                        }
                    }
                }
            }
        }
    }
    let mut updated = HashSet::new();
    for attrs in sessions.values() {
        merge(&state, attrs, "GenAI telemetry", false, &mut updated);
    }
    (
        StatusCode::OK,
        Json(
            json!({"ok": true, "datapoints_processed": processed, "tasks_updated": updated.len()}),
        ),
    )
}

fn merge(
    state: &AppState,
    attrs: &Attributes,
    name: &str,
    failed: bool,
    updated: &mut HashSet<String>,
) {
    let (mut source, session) = identity(attrs);
    let explicit = text(attrs, &["task.id"]);
    if let Some(task) = explicit
        .as_ref()
        .and_then(|id| state.tasks.get(id))
        .filter(|task| task.node_id == state.node.node_id)
    {
        // Authenticated local task ownership beats the model vendor (e.g. OpenCode/OpenAI).
        source = task.source_id.clone();
    }
    let otlp_id = format!("otlp:{source}:{session}");
    let native_id = format!("{source}:{session}");
    // Prefer a live native hook task for the same session. Never modify a remote node's task.
    let id = explicit
        .iter()
        .chain([&native_id, &otlp_id])
        .find(|id| {
            state
                .tasks
                .get(*id)
                .is_some_and(|t| t.node_id == state.node.node_id && t.source_id == source)
        })
        .cloned()
        .unwrap_or_else(|| otlp_id.clone());
    let before = state.task_hashes.get(&id).map(|hash| *hash);
    let now = now_ms();
    state.mutate_task(&id, |current| {
        if current
            .as_ref()
            .is_some_and(|t| t.node_id != state.node.node_id)
        {
            return None;
        }
        let mut task = current.unwrap_or_else(|| TaskItem {
            id: id.clone(),
            node_id: state.node.node_id.clone(),
            source_id: source.clone(),
            parent_id: None,
            kind: "agent.session".into(),
            title: format!("{source} · {}", clip(name, 100)),
            status: TaskStatus::Running,
            severity: TaskStatus::Running.default_severity(),
            progress: None,
            tags: vec!["agent".into(), "otlp".into()],
            badge: "telemetry".into(),
            summary: clip(name, 240),
            metrics: vec![],
            payload: json!({"provider": "otlp", "session_id": session}),
            raw: None,
            actions: vec![],
            started_at: Some(now),
            updated_at: now,
            ttl_ms: Some(4 * 60 * 60 * 1000),
            space_id: None,
            artifacts: vec![],
            decision: None,
            telemetry: None,
            context_capsule_id: None,
        });
        let telemetry = task.telemetry.get_or_insert_with(AgentTelemetry::default);
        if let Some(model) = text(attrs, &["gen_ai.response.model", "gen_ai.request.model"]) {
            if telemetry.model.as_ref() != Some(&model) {
                telemetry.context_max_tokens = model_window(&model);
            }
            telemetry.model = Some(model);
        }
        if let Some(max) = tokens(
            attrs,
            &[
                "gen_ai.context.max_tokens",
                "gen_ai.request.context_window",
                "gen_ai.context_max_tokens",
                "context.max_tokens",
                "context_max_tokens",
            ],
        )
        .filter(|n| *n > 0)
        {
            telemetry.context_max_tokens = Some(max);
        }
        update_usage(telemetry, &mut task.payload, attrs);
        if telemetry.context_max_tokens.is_none() {
            telemetry.context_max_tokens = Some(match source.as_str() {
                "gemini" => 1_000_000,
                "claude-code" => 200_000,
                _ => 128_000,
            });
        }
        update_cost(telemetry, &mut task.payload, attrs);
        if let Some(tool) = text(attrs, &["gen_ai.tool.name", "tool.name"]) {
            telemetry.current_tool = Some(tool);
        }
        if let Some(cwd) = text(attrs, &["process.cwd", "cwd"]) {
            telemetry.cwd = Some(cwd);
        }
        task.updated_at = now;
        let span_id = attrs.get("_otlp.span_id").and_then(Value::as_str);
        let replay = span_id.is_some_and(|id| {
            task.payload
                .pointer("/_meta/otlp_failure_spans")
                .and_then(Value::as_array)
                .is_some_and(|ids| ids.iter().any(|value| value.as_str() == Some(id)))
        });
        if failed && !replay {
            if let Some(id) = span_id {
                if !task.payload.is_object() {
                    task.payload = json!({});
                }
                if !task.payload.get("_meta").is_some_and(Value::is_object) {
                    task.payload["_meta"] = json!({});
                }
                let mut ids = task
                    .payload
                    .pointer("/_meta/otlp_failure_spans")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if ids.len() >= 8 {
                    ids.remove(0);
                }
                ids.push(json!(id));
                task.payload["_meta"]["otlp_failure_spans"] = json!(ids);
            }
            task.status = TaskStatus::Failed;
            task.severity = TaskStatus::Failed.default_severity();
            let error =
                text(attrs, &["exception.message", "error.type"]).unwrap_or_else(|| name.into());
            let tool =
                text(attrs, &["gen_ai.tool.name", "tool.name"]).unwrap_or_else(|| name.into());
            state
                .guardrails
                .record_failure(&mut task, &tool, &error, now);
        }
        Some(task)
    });
    if state.task_hashes.get(&id).map(|hash| *hash) != before {
        updated.insert(id);
    }
}

/// Metrics may arrive in separate exports. Keep each observation rather than turning
/// an output-only update into a new context total (or losing the cached/input ratio).
fn update_usage(telemetry: &mut AgentTelemetry, payload: &mut Value, attrs: &Attributes) {
    let keys = ["input_tokens", "output_tokens", "cache_read_tokens"];
    let observations = [
        tokens(attrs, &["gen_ai.usage.input_tokens"]),
        tokens(attrs, &["gen_ai.usage.output_tokens"]),
        tokens(attrs, &["gen_ai.usage.cache_read_input_tokens"]),
    ];
    let previous = payload.pointer("/_meta/otlp_token_usage");
    let values: [Option<u64>; 3] = std::array::from_fn(|index| {
        observations[index].or_else(|| previous?.get(keys[index])?.as_u64())
    });
    if observations.iter().any(Option::is_some) {
        if !payload.is_object() {
            *payload = json!({});
        }
        if !payload.get("_meta").is_some_and(Value::is_object) {
            payload["_meta"] = json!({});
        }
        payload["_meta"]["otlp_token_usage"] = json!({
            "input_tokens": values[0], "output_tokens": values[1], "cache_read_tokens": values[2],
        });
    }
    let [input, output, cached] = values;
    if let Some(used) = tokens(
        attrs,
        &["gen_ai.context.used_tokens", "context_used_tokens"],
    )
    .or_else(|| {
        (observations.iter().any(Option::is_some) && (input.is_some() || cached.is_some()))
            // GenAI input_tokens includes cached tokens, unlike raw Anthropic usage.
            .then(|| {
                input
                    .or(cached)
                    .unwrap_or(0)
                    .saturating_add(output.unwrap_or(0))
            })
    }) {
        telemetry.context_used_tokens = Some(used);
    }
    if observations[0].is_some() || observations[2].is_some() {
        if let Some(denominator) = input.or(cached) {
            telemetry.cache_hit_ratio = Some(if denominator == 0 {
                0.0
            } else {
                (cached.unwrap_or(0) as f64 / denominator as f64).clamp(0.0, 1.0) as f32
            });
        }
    }
}

/// Normalize request spans and DELTA metrics into the cumulative task cost contract.
/// Absolute/cumulative observations are alternatives, not extra charges for the same requests.
fn update_cost(telemetry: &mut AgentTelemetry, payload: &mut Value, attrs: &Attributes) {
    let previous = telemetry.cost_usd.unwrap_or(0.0);
    if let Some(cost) =
        number(attrs, &["gen_ai.usage.cost", "gen_ai.cost.usd"]).filter(|n| *n >= 0.0)
    {
        let total = if let Some(id) = attrs.get("_otlp.span_id").and_then(Value::as_str) {
            fold_cost(payload, "otlp_span_cost", &json!([[id, cost]]), 0.0)
        } else {
            cost
        };
        telemetry.cost_usd = Some(previous.max(total));
    }
    if let Some(deltas) = attrs.get("_otlp.delta_costs") {
        let total = fold_cost(payload, "otlp_delta_cost", deltas, previous);
        telemetry.cost_usd = Some(telemetry.cost_usd.unwrap_or(previous).max(total));
    }
}

fn fold_cost(payload: &mut Value, key: &str, observations: &Value, baseline: f64) -> f64 {
    if !payload.is_object() {
        *payload = json!({});
    }
    if !payload.get("_meta").is_some_and(Value::is_object) {
        payload["_meta"] = json!({});
    }
    let meta = &mut payload["_meta"];
    let mut total = meta
        .get(key)
        .and_then(|v| v.get("total"))
        .and_then(Value::as_f64)
        .unwrap_or(baseline);
    let mut ids = meta
        .get(key)
        .and_then(|v| v.get("ids"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for observation in observations.as_array().into_iter().flatten() {
        let (Some(id), Some(cost)) = (
            observation.get(0).and_then(Value::as_str),
            observation.get(1).and_then(Value::as_f64),
        ) else {
            continue;
        };
        if !cost.is_finite() || cost < 0.0 || ids.iter().any(|seen| seen.as_str() == Some(id)) {
            continue;
        }
        let next = total + cost;
        if !next.is_finite() {
            continue;
        }
        total = next;
        if ids.len() >= 128 {
            ids.remove(0);
        }
        ids.push(json!(id));
    }
    meta[key] = json!({"total": total, "ids": ids});
    total
}

fn identity(attrs: &Attributes) -> (String, String) {
    let system = text(attrs, &["gen_ai.system", "gen_ai.provider.name"])
        .unwrap_or_default()
        .to_ascii_lowercase();
    let service = text(attrs, &["service.name"]).map(|name| normalize_source(&name));
    let adapter = service.as_deref().and_then(|name| match name {
        "claude" | "claude-code" => Some("claude-code"),
        "codex" => Some("codex"),
        "opencode" | "open-code" => Some("opencode"),
        "gemini" | "gemini-cli" => Some("gemini"),
        "cursor" | "cursor-agent" => Some("cursor"),
        "aider" => Some("aider"),
        "orca" => Some("orca"),
        _ => None,
    });
    let source = if let Some(adapter) = adapter {
        adapter.into()
    } else {
        match system.as_str() {
            "anthropic" | "claude_code" | "claude-code" | "claude" => "claude-code".into(),
            "openai" | "codex" => "codex".into(),
            "google" | "gemini" | "google_genai" | "gcp.vertex_ai" => "gemini".into(),
            "opencode" | "open_code" => "opencode".into(),
            _ => text(attrs, &["service.name"])
                .map(|s| normalize_source(&s))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "otlp".into()),
        }
    };
    let session = text(
        attrs,
        &[
            "session.id",
            "gen_ai.conversation.id",
            "task.id",
            "service.instance.id",
        ],
    )
    .unwrap_or_else(|| "default".into());
    (source, clip(&session, 192))
}

fn normalize_source(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars().take(96) {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').into()
}

fn model_window(model: &str) -> Option<u64> {
    crate::collectors::claude_code::model_context_window(model)
}

fn attributes(node: Option<&Value>) -> Attributes {
    let mut out = Attributes::new();
    for attr in node
        .and_then(|v| v.get("attributes"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let (Some(key), Some(value)) =
            (attr.get("key").and_then(Value::as_str), attr.get("value"))
        {
            out.insert(key.into(), any_value(value).clone());
        }
    }
    out
}

fn any_value(value: &Value) -> &Value {
    [
        "stringValue",
        "string_value",
        "intValue",
        "int_value",
        "doubleValue",
        "double_value",
        "boolValue",
        "bool_value",
    ]
    .iter()
    .find_map(|key| value.get(key))
    .unwrap_or(value)
}

fn numeric(value: &Value) -> Option<f64> {
    let value = any_value(value);
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| n.is_finite())
}

fn number(attrs: &Attributes, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .find_map(|key| attrs.get(*key).and_then(numeric))
}
fn tokens(attrs: &Attributes, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|key| {
        let value = any_value(attrs.get(*key)?);
        value
            .as_u64()
            .or_else(|| value.as_str()?.parse().ok())
            .or_else(|| {
                numeric(value)
                    .filter(|n| *n >= 0.0 && n.fract() == 0.0)
                    .map(|n| n as u64)
            })
    })
}
fn text(attrs: &Attributes, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        attrs
            .get(*key)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    })
}
fn field<'a>(node: &'a Value, camel: &str, snake: &str) -> Option<&'a Value> {
    node.get(camel).or_else(|| node.get(snake))
}
fn array<'a>(node: &'a Value, camel: &str, snake: &str) -> Option<&'a [Value]> {
    field(node, camel, snake)?.as_array().map(Vec::as_slice)
}
fn scopes<'a>(resource: &'a Value, camel: &str, snake: &str, legacy: &str) -> &'a [Value] {
    array(resource, camel, snake)
        .or_else(|| array(resource, legacy, legacy))
        .unwrap_or(&[])
}
fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}
fn invalid(message: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"ok": false, "error": message})),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_usage_and_incremental_cost_keep_prior_observations() {
        let mut telemetry = AgentTelemetry::default();
        let mut payload = json!({});
        let mut attrs = Attributes::from([
            ("gen_ai.usage.input_tokens".into(), json!(2000)),
            ("gen_ai.usage.output_tokens".into(), json!(300)),
            ("gen_ai.usage.cache_read_input_tokens".into(), json!(1000)),
        ]);
        update_usage(&mut telemetry, &mut payload, &attrs);
        attrs = Attributes::from([("gen_ai.usage.output_tokens".into(), json!(400))]);
        update_usage(&mut telemetry, &mut payload, &attrs);
        assert_eq!(telemetry.context_used_tokens, Some(2400));
        assert_eq!(telemetry.cache_hit_ratio, Some(0.5));
        attrs = Attributes::from([(
            "_otlp.delta_costs".into(),
            json!([["one", 0.01], ["two", 0.01]]),
        )]);
        update_cost(&mut telemetry, &mut payload, &attrs);
        update_cost(&mut telemetry, &mut payload, &attrs);
        assert_eq!(telemetry.cost_usd, Some(0.02));
        attrs = Attributes::from([("gen_ai.usage.cost".into(), json!(0.02))]);
        update_cost(&mut telemetry, &mut payload, &attrs);
        assert_eq!(telemetry.cost_usd, Some(0.02));
    }

    #[test]
    fn otlp_anyvalue_aliases_and_identity() {
        let attrs = attributes(Some(&json!({"attributes": [
            {"key": "gen_ai.system", "value": {"string_value": "anthropic"}},
            {"key": "session.id", "value": {"stringValue": "s1"}},
            {"key": "gen_ai.usage.input_tokens", "value": {"intValue": "170000"}},
            {"key": "gen_ai.cost.usd", "value": {"double_value": 1.25}}
        ]})));
        assert_eq!(identity(&attrs), ("claude-code".into(), "s1".into()));
        assert_eq!(tokens(&attrs, &["gen_ai.usage.input_tokens"]), Some(170000));
        assert_eq!(number(&attrs, &["gen_ai.cost.usd"]), Some(1.25));
    }
}
