//! Convert only the stateless Responses operations used by local coding agents.
use super::*;

fn content(value: &Value, images: bool) -> Result<Value> {
    if value.is_string() {
        return Ok(value.clone());
    }
    if value.is_null() {
        return Ok(json!(""));
    }
    let parts = value.as_array().context("Expected text or content parts")?;
    let mut result = vec![];
    for part in parts {
        match part["type"].as_str().unwrap_or("") {
            "input_text" | "output_text" | "text" => {
                result.push(json!({"type":"text", "text":part["text"].as_str().context("Missing content text")?}));
            }
            "input_image" if images => {
                let url = part["image_url"]
                    .as_str()
                    .context("Missing inline image URL")?;
                ensure!(
                    url.starts_with("data:image/"),
                    "Managed models accept inline images only"
                );
                result.push(json!({"type":"image_url", "image_url":{"url":url}}));
            }
            kind => anyhow::bail!("Unsupported local-model content: {kind}"),
        }
    }
    if result.iter().all(|p| p["type"] == "text") {
        Ok(Value::String(
            result.iter().map(|p| p["text"].as_str().unwrap()).collect(),
        ))
    } else {
        Ok(Value::Array(result))
    }
}

fn add_tools(
    source: &[Value],
    namespace: Option<&str>,
    tools: &mut Vec<Tool>,
    definitions: &mut Vec<Value>,
) -> Result<()> {
    for t in source {
        let kind = t["type"].as_str().context("Missing tool type")?;
        let name = t["name"].as_str().context("Missing tool name")?;
        ensure!(!name.is_empty() && name.len() <= 256, "Invalid tool name");
        if kind == "namespace" {
            ensure!(
                namespace.is_none(),
                "Nested tool namespaces are unsupported"
            );
            add_tools(
                t["tools"].as_array().context("Missing namespace tools")?,
                Some(name),
                tools,
                definitions,
            )?;
            continue;
        }
        ensure!(
            matches!(kind, "function" | "custom"),
            "Unsupported local-model tool: {kind}"
        );
        ensure!(tools.len() < MAX_TOOLS, "Too many local-model tools");
        ensure!(
            !tools
                .iter()
                .any(|t| t.name == name && t.namespace.as_deref() == namespace),
            "Duplicate tool name"
        );
        // A generated wire name avoids collisions and engine-specific restrictions
        // on punctuation. Return the original name/namespace to Codex.
        let wire = format!("rode_tool_{}", tools.len());
        let custom = kind == "custom";
        let mut description = format!(
            "{}{}\n{}",
            namespace.map(|s| format!("{s}.")).unwrap_or_default(),
            name,
            t["description"].as_str().unwrap_or("")
        );
        let parameters = if custom {
            if t["format"]["type"] == "grammar" {
                description.push_str("\nThe input must follow this grammar:\n");
                description.push_str(
                    t["format"]["definition"]
                        .as_str()
                        .context("Missing custom-tool grammar")?,
                );
            }
            json!({"type":"object", "properties":{"input":{"type":"string"}}, "required":["input"], "additionalProperties":false})
        } else {
            t.get("parameters")
                .cloned()
                .unwrap_or(json!({"type":"object", "properties":{}}))
        };
        definitions.push(json!({"type":"function", "function":{"name":wire, "description":description, "parameters":parameters}}));
        tools.push(Tool {
            wire,
            name: name.into(),
            namespace: namespace.map(str::to_owned),
            custom,
        });
    }
    Ok(())
}

pub(super) fn translate(
    body: Value,
    profile: &super::super::inference::Profile,
) -> Result<Request> {
    ensure!(
        body["stream"] == true,
        "Managed Responses requires stream=true"
    );
    ensure!(
        body.get("previous_response_id").is_none_or(Value::is_null)
            && body.get("conversation").is_none_or(Value::is_null),
        "Send full history; managed Responses is stateless"
    );
    ensure!(
        body.get("background")
            .is_none_or(|v| v.is_null() || v == false),
        "Background Responses is unsupported"
    );
    let mut tools = vec![];
    let mut definitions = vec![];
    if let Some(source) = body.get("tools") {
        add_tools(
            source.as_array().context("Expected tools array")?,
            None,
            &mut tools,
            &mut definitions,
        )?;
    }
    let mut messages: Vec<Value> = vec![];
    let mut historical_tools = std::collections::BTreeMap::new();
    if let Some(instructions) = body["instructions"].as_str() {
        messages.push(json!({"role":"system", "content":instructions}));
    }
    let input = match &body["input"] {
        Value::String(text) => vec![json!({"type":"message", "role":"user", "content":text})],
        Value::Array(items) => items.clone(),
        _ => anyhow::bail!("Expected Responses input text or array"),
    };
    for item in input {
        match item["type"].as_str().unwrap_or("message") {
            "message" => {
                let role = item["role"].as_str().context("Missing message role")?;
                ensure!(
                    matches!(role, "system" | "developer" | "assistant" | "user"),
                    "Unsupported message role"
                );
                messages.push(json!({"role":if role == "developer" {"system"} else {role}, "content":content(&item["content"], role == "user")?}));
            }
            "function_call" | "custom_tool_call" => {
                let name = item["name"]
                    .as_str()
                    .context("Missing historical tool name")?;
                let namespace = item["namespace"].as_str();
                let tool = tools
                    .iter()
                    .find(|t| t.name == name && t.namespace.as_deref() == namespace);
                // Old calls remain valid history after an advertised tool is
                // removed. Give them a private history name without advertising
                // them again or accepting new calls to those retired tools.
                let wire = if let Some(tool) = tool {
                    tool.wire.clone()
                } else {
                    ensure!(
                        historical_tools.len() < MAX_TOOLS,
                        "Too many historical tools"
                    );
                    let next = format!("rode_history_{}", historical_tools.len());
                    historical_tools
                        .entry((name.to_owned(), namespace.map(str::to_owned)))
                        .or_insert(next)
                        .clone()
                };
                let arguments = if item["type"] == "custom_tool_call" {
                    json!({"input":item["input"].as_str().context("Missing custom tool input")?})
                        .to_string()
                } else {
                    item["arguments"]
                        .as_str()
                        .context("Missing function arguments")?
                        .to_owned()
                };
                let call = json!({"id":item["call_id"].as_str().context("Missing call ID")?, "type":"function", "function":{"name":wire, "arguments":arguments}});
                if messages.last().is_none_or(|m| m["role"] != "assistant") {
                    messages.push(json!({"role":"assistant", "content":null, "tool_calls":[]}));
                }
                let message = messages.last_mut().unwrap();
                if message.get("tool_calls").is_none() {
                    message["tool_calls"] = json!([]);
                }
                message["tool_calls"].as_array_mut().unwrap().push(call);
            }
            "function_call_output" | "custom_tool_call_output" => {
                messages.push(json!({"role":"tool", "tool_call_id":item["call_id"].as_str().context("Missing tool output call ID")?, "content":content(&item["output"], false)?}));
            }
            // Reasoning is not executable conversation history. The caller retains
            // it; Chat Completions models receive the user/assistant/tool exchange.
            "reasoning" => {}
            kind => anyhow::bail!("Unsupported local-model input item: {kind}"),
        }
    }
    // Chat templates usually accept a single initial system message.
    let mut head = vec![];
    let mut rest = vec![];
    for mut message in messages {
        if message["role"] == "system" && rest.is_empty() {
            head.push(
                message["content"]
                    .as_str()
                    .context("Invalid system content")?
                    .to_owned(),
            );
        } else {
            if message["role"] == "system" {
                message["role"] = json!("user");
            }
            rest.push(message);
        }
    }
    if !head.is_empty() {
        rest.insert(0, json!({"role":"system", "content":head.join("\n\n")}));
    }
    let output = match body.get("max_output_tokens") {
        None | Some(Value::Null) => u64::from(profile.output),
        Some(v) => v
            .as_u64()
            .filter(|n| *n > 0)
            .context("Invalid max_output_tokens")?
            .min(u64::from(profile.output)),
    };
    let mut chat = json!({"model":body["model"], "messages":rest, "stream":true, "stream_options":{"include_usage":true}, "max_tokens":output});
    if !definitions.is_empty() {
        chat["tools"] = definitions.into();
    }
    if let Some(choice) = body.get("tool_choice") {
        if let Some(name) = choice.as_str() {
            ensure!(
                matches!(name, "auto" | "none" | "required"),
                "Unsupported tool choice"
            );
            chat["tool_choice"] = choice.clone();
        } else {
            let tool = tools
                .iter()
                .find(|t| {
                    t.name == choice["name"].as_str().unwrap_or("")
                        && t.namespace.as_deref() == choice["namespace"].as_str()
                })
                .context("Unknown tool choice")?;
            chat["tool_choice"] = json!({"type":"function", "function":{"name":tool.wire}});
        }
    }
    for name in ["parallel_tool_calls", "temperature", "top_p"] {
        if let Some(value) = body.get(name) {
            chat[name] = value.clone();
        }
    }
    if let Some(effort) = body["reasoning"].get("effort") {
        chat["reasoning_effort"] = effort.clone();
    }
    if let Some(format) = body["text"].get("format") {
        if format["type"] == "json_schema" {
            let mut schema = format.clone();
            schema
                .as_object_mut()
                .context("Invalid output format")?
                .remove("type");
            chat["response_format"] = json!({"type":"json_schema", "json_schema":schema});
        } else {
            chat["response_format"] = format.clone();
        }
    }
    if profile.backend == super::super::inference::Backend::Colibri {
        match profile.colibri_thinking {
            super::super::inference::Thinking::Default => {}
            mode => {
                chat["chat_template_kwargs"] =
                    json!({"enable_thinking":mode == super::super::inference::Thinking::On});
            }
        }
    }
    Ok(Request { body: chat, tools })
}
