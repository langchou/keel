use crate::types::EngineId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Sentinel config option id synthesized when an ACP agent only reports legacy
/// `models.availableModels` instead of standard `configOptions`.
pub const LEGACY_MODEL_CONFIG_ID: &str = "__legacy_model__";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpConfigChoice {
    pub value: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpConfigOption {
    pub id: String,
    pub name: String,
    pub category: String,
    pub current_value: String,
    pub options: Vec<AcpConfigChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpEngineConfigState {
    pub engine: EngineId,
    pub thread_id: Option<String>,
    pub session_id: Option<String>,
    pub options: Vec<AcpConfigOption>,
    /// Per-model effort option snapshot keyed by model `value`.
    /// - Absent key: model has not been probed yet.
    /// - `None` (`null` in JSON): probed and confirmed this model supports NO effort levels.
    /// - `Some(opt)`: probed and confirmed exact effort levels supported by this model.
    #[serde(default)]
    pub effort_by_model: HashMap<String, Option<AcpConfigOption>>,
    pub supports_model: bool,
    pub supports_effort: bool,
    #[serde(default)]
    pub pending_for_next_turn: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetAcpConfigRequest {
    pub engine: EngineId,
    pub thread_id: Option<String>,
    pub cwd: Option<String>,
    pub config_id: String,
    pub value: String,
}

/// Normalize heterogeneous ACP config option categories into canonical frontend buckets:
/// - `"model"` for model selectors
/// - `"effort"` for `thought_level` / `reasoning_effort` / `effort` / `thinking_level`
/// - `"mode"` for session mode selectors
/// - raw trimmed category (or id) otherwise.
pub fn normalize_category(raw_category: Option<&str>, id: &str) -> String {
    let raw = raw_category.map(str::trim).filter(|s| !s.is_empty());
    let candidate = raw.unwrap_or_else(|| id.trim());
    match candidate.to_lowercase().as_str() {
        "model" | "models" | "__legacy_model__" => "model".to_string(),
        "thought_level"
        | "thoughtlevel"
        | "thinking_level"
        | "thinkinglevel"
        | "reasoning_effort"
        | "reasoningeffort"
        | "effort"
        | "reasoning" => "effort".to_string(),
        "mode" | "session_mode" | "sessionmode" => "mode".to_string(),
        _ => candidate.to_string(),
    }
}

fn extract_choices(
    val: &Value,
    group_label: Option<&str>,
    seen: &mut HashSet<String>,
    out: &mut Vec<AcpConfigChoice>,
) {
    let Some(arr) = val.as_array() else {
        return;
    };

    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };

        // Support grouped ACP select option schemas: `{ group/name, options: [...] }`.
        if let Some(nested) = obj.get("options").filter(|v| v.is_array()) {
            let next_group = obj
                .get("name")
                .or_else(|| obj.get("label"))
                .or_else(|| obj.get("group"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or(group_label);
            extract_choices(nested, next_group, seen, out);
            continue;
        }

        let Some(value) = obj
            .get("value")
            .or_else(|| obj.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        if !seen.insert(value.to_string()) {
            continue;
        }

        let name = obj
            .get("name")
            .or_else(|| obj.get("label"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(value)
            .to_string();

        let description = obj
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| group_label.map(str::to_string));

        out.push(AcpConfigChoice {
            value: value.to_string(),
            name,
            description,
        });
    }
}

/// Parse ACP `session/new`, `session/load`, or `session/set_config_option` responses into
/// normalized `AcpConfigOption` entries.
///
/// 1. Parses standard `configOptions` (supporting both flat and grouped `options` arrays).
/// 2. If no `"model"` option was present in `configOptions`, falls back to legacy
///    `models.availableModels` + `models.currentModelId` and synthesizes an option with
///    `id: "__legacy_model__"`, `category: "model"`.
pub fn parse_session_config_options(result: &Value) -> Vec<AcpConfigOption> {
    let mut parsed: Vec<AcpConfigOption> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();

    if let Some(arr) = result
        .get("configOptions")
        .or_else(|| result.get("config_options"))
        .and_then(Value::as_array)
    {
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let Some(id) = obj
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if !seen_ids.insert(id.to_string()) {
                continue;
            }

            let name = obj
                .get("name")
                .or_else(|| obj.get("label"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .to_string();

            let category = normalize_category(obj.get("category").and_then(Value::as_str), id);
            let current_value = obj
                .get("currentValue")
                .or_else(|| obj.get("current_value"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string();

            let mut choices = Vec::new();
            let mut seen_choice_vals = HashSet::new();
            if let Some(opts_val) = obj.get("options") {
                extract_choices(opts_val, None, &mut seen_choice_vals, &mut choices);
            }

            if choices.is_empty() && current_value.is_empty() {
                continue;
            }

            parsed.push(AcpConfigOption {
                id: id.to_string(),
                name,
                category,
                current_value,
                options: choices,
            });
        }
    }

    // Legacy fallback: synthesize a model selector from `models.availableModels` when
    // standard `configOptions` did not include a model entry.
    let has_model = parsed.iter().any(|opt| opt.category == "model");
    if !has_model {
        if let Some(models_obj) = result.get("models").and_then(Value::as_object) {
            let mut choices = Vec::new();
            let mut seen_model_ids = HashSet::new();
            if let Some(arr) = models_obj
                .get("availableModels")
                .or_else(|| models_obj.get("available_models"))
                .and_then(Value::as_array)
            {
                for item in arr {
                    let Some(obj) = item.as_object() else {
                        continue;
                    };
                    let Some(model_id) = obj
                        .get("modelId")
                        .or_else(|| obj.get("model_id"))
                        .or_else(|| obj.get("id"))
                        .or_else(|| obj.get("value"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    if !seen_model_ids.insert(model_id.to_string()) {
                        continue;
                    }
                    let name = obj
                        .get("name")
                        .or_else(|| obj.get("label"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(model_id)
                        .to_string();
                    let description = obj
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    choices.push(AcpConfigChoice {
                        value: model_id.to_string(),
                        name,
                        description,
                    });
                }
            }

            if !choices.is_empty() {
                let current_value = models_obj
                    .get("currentModelId")
                    .or_else(|| models_obj.get("current_model_id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| choices[0].value.clone());

                parsed.insert(
                    0,
                    AcpConfigOption {
                        id: LEGACY_MODEL_CONFIG_ID.to_string(),
                        name: "Model".to_string(),
                        category: "model".to_string(),
                        current_value,
                        options: choices,
                    },
                );
            }
        }
    }

    parsed
}

/// Order saved `(config_id, value)` overrides deterministically so model selection is ALWAYS
/// applied BEFORE effort / thinking-level selection (switching models can dynamically update
/// the available `thought_level` choices on agents like `agy`).
pub fn order_config_overrides(prefs: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut entries: Vec<(u8, String, String)> = prefs
        .iter()
        .filter(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty())
        .map(|(k, v)| {
            let rank = match normalize_category(None, k).as_str() {
                "model" => 0,
                "effort" => 1,
                "mode" => 2,
                _ => 3,
            };
            (rank, k.clone(), v.clone())
        })
        .collect();

    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    entries.into_iter().map(|(_, k, v)| (k, v)).collect()
}

/// Merge saved per-engine preferences into a cached or probed option list without letting
/// stale/unsupported values corrupt valid agent choices.
pub fn apply_preferences_to_options(
    options: &[AcpConfigOption],
    prefs: &HashMap<String, String>,
) -> Vec<AcpConfigOption> {
    options
        .iter()
        .cloned()
        .map(|mut opt| {
            if let Some(preferred) = prefs.get(&opt.id) {
                let trimmed = preferred.trim();
                if !trimmed.is_empty()
                    && (opt.options.is_empty() || opt.options.iter().any(|c| c.value == trimmed))
                {
                    opt.current_value = trimmed.to_string();
                }
            }
            opt
        })
        .collect()
}

/// Update `current_value` in place for a matching `config_id`. Returns `true` if updated.
pub fn update_option_value(options: &mut [AcpConfigOption], config_id: &str, value: &str) -> bool {
    if let Some(opt) = options.iter_mut().find(|o| o.id == config_id) {
        opt.current_value = value.to_string();
        return true;
    }
    false
}

/// Extract the active model's value from a normalized config option list, if any.
pub fn current_model_value(options: &[AcpConfigOption]) -> Option<String> {
    options
        .iter()
        .find(|o| o.category == "model")
        .map(|o| o.current_value.trim())
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

/// Extract the active effort / thinking-level option if present and non-empty.
pub fn find_effort_option(options: &[AcpConfigOption]) -> Option<AcpConfigOption> {
    options
        .iter()
        .find(|o| o.category == "effort" && !o.options.is_empty())
        .cloned()
}

/// Build the per-model effort capability map from cached per-model snapshots and the active options,
/// overlaying saved preferences only when valid for each specific model.
pub fn build_effort_by_model(
    options_by_model: &HashMap<String, Vec<AcpConfigOption>>,
    current_options: &[AcpConfigOption],
    prefs: &HashMap<String, String>,
    per_model_effort: &HashMap<String, (String, String)>,
) -> HashMap<String, Option<AcpConfigOption>> {
    let mut map: HashMap<String, Option<AcpConfigOption>> = HashMap::new();

    for (model_val, model_opts) in options_by_model {
        let effort = find_effort_option(model_opts).map(|mut opt| {
            let preferred = per_model_effort
                .get(model_val)
                .filter(|(cid, _)| *cid == opt.id)
                .map(|(_, val)| val.as_str())
                .or_else(|| prefs.get(&opt.id).map(String::as_str));
            if let Some(pref_val) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
                if opt.options.iter().any(|c| c.value == pref_val) {
                    opt.current_value = pref_val.to_string();
                }
            }
            opt
        });
        map.insert(model_val.clone(), effort);
    }

    if let Some(cur_model) = current_model_value(current_options) {
        map.insert(cur_model, find_effort_option(current_options));
    }

    map
}

/// Build an `AcpEngineConfigState` summary with derived capability flags and per-model effort map.
pub fn build_engine_config_state_with_map(
    engine: EngineId,
    thread_id: Option<String>,
    session_id: Option<String>,
    options: Vec<AcpConfigOption>,
    effort_by_model: HashMap<String, Option<AcpConfigOption>>,
) -> AcpEngineConfigState {
    let supports_model = options
        .iter()
        .any(|o| o.category == "model" && !o.options.is_empty());
    let supports_effort = options
        .iter()
        .any(|o| o.category == "effort" && !o.options.is_empty());

    AcpEngineConfigState {
        engine,
        thread_id,
        session_id,
        options,
        effort_by_model,
        supports_model,
        supports_effort,
        pending_for_next_turn: false,
    }
}

/// Build an `AcpEngineConfigState` summary with derived capability flags.
pub fn build_engine_config_state(
    engine: EngineId,
    thread_id: Option<String>,
    session_id: Option<String>,
    options: Vec<AcpConfigOption>,
) -> AcpEngineConfigState {
    let empty_by_model = HashMap::new();
    let empty_prefs = HashMap::new();
    let empty_per_model = HashMap::new();
    let effort_by_model =
        build_effort_by_model(&empty_by_model, &options, &empty_prefs, &empty_per_model);
    build_engine_config_state_with_map(engine, thread_id, session_id, options, effort_by_model)
}
