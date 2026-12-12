//! Bounded Chat Completions SSE to Responses events, with explicit completion.
use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    arguments: String,
}
pub(super) struct Events<'a, W> {
    writer: &'a mut W,
    id: String,
    model: String,
    sequence: u64,
    tools: Vec<Tool>,
    calls: BTreeMap<u64, Call>,
    items: Vec<Value>,
    text: Option<usize>,
    reasoning: Option<usize>,
    retained: usize,
    finish: Option<String>,
    usage: Value,
}
impl<'a, W: Write> Events<'a, W> {
    pub fn new(writer: &'a mut W, model: &str, tools: Vec<Tool>) -> Result<Self> {
        let mut this = Self {
            writer,
            id: format!("resp_{}", crate::new_id()?),
            model: model.into(),
            sequence: 0,
            tools,
            calls: BTreeMap::new(),
            items: vec![],
            text: None,
            reasoning: None,
            retained: 0,
            finish: None,
            usage: Value::Null,
        };
        this.emit(
            "response.created",
            json!({"response":this.response("in_progress")}),
        )?;
        this.emit(
            "response.in_progress",
            json!({"response":this.response("in_progress")}),
        )?;
        Ok(this)
    }
    fn response(&self, status: &str) -> Value {
        json!({"id":self.id, "object":"response", "model":self.model,
            "created_at":0, "status":status, "output":self.items, "usage":self.usage,
            "error":null, "incomplete_details":if status == "incomplete" { json!({"reason":"max_output_tokens"}) } else {Value::Null}})
    }
    fn emit(&mut self, kind: &str, mut value: Value) -> Result<()> {
        value["type"] = kind.into();
        value["sequence_number"] = self.sequence.into();
        self.sequence += 1;
        writeln!(self.writer, "event: {kind}\ndata: {value}\n")?;
        self.writer.flush()?;
        Ok(())
    }
    fn retain(&mut self, bytes: usize) -> Result<()> {
        self.retained = self
            .retained
            .checked_add(bytes)
            .context("Model response size overflow")?;
        ensure!(self.retained <= LIMIT, "Model response exceeds 32 MiB");
        Ok(())
    }
    fn append_text(&mut self, text: &str, reasoning: bool) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        self.retain(text.len())?;
        let existing = if reasoning { self.reasoning } else { self.text };
        let index = if let Some(index) = existing {
            index
        } else {
            let index = self.items.len();
            let id = format!("{}_{}", self.id, index);
            let item = if reasoning {
                json!({"type":"reasoning", "id":id, "summary":[]})
            } else {
                json!({"type":"message", "role":"assistant", "status":"in_progress", "id":id, "content":[]})
            };
            self.items.push(item.clone());
            self.emit(
                "response.output_item.added",
                json!({"output_index":index, "item":item}),
            )?;
            if reasoning {
                self.reasoning = Some(index);
                let part = json!({"type":"summary_text", "text":""});
                self.items[index]["summary"] = json!([part]);
                self.emit(
                    "response.reasoning_summary_part.added",
                    json!({"output_index":index, "item_id":id, "summary_index":0, "part":part}),
                )?;
            } else {
                self.text = Some(index);
                let part = json!({"type":"output_text", "text":"", "annotations":[]});
                self.items[index]["content"] = json!([part]);
                self.emit(
                    "response.content_part.added",
                    json!({"output_index":index, "item_id":id, "content_index":0, "part":part}),
                )?;
            }
            index
        };
        let field = if reasoning { "summary" } else { "content" };
        let target = &mut self.items[index][field][0]["text"];
        target.as_str().context("Invalid response text")?;
        if let Value::String(value) = target {
            value.push_str(text);
        }
        let mut value =
            json!({"output_index":index, "item_id":self.items[index]["id"], "delta":text});
        value[if reasoning {
            "summary_index"
        } else {
            "content_index"
        }] = 0.into();
        self.emit(
            if reasoning {
                "response.reasoning_summary_text.delta"
            } else {
                "response.output_text.delta"
            },
            value,
        )
    }
    pub fn chunk(&mut self, chunk: Value) -> Result<()> {
        ensure!(
            chunk.get("error").is_none_or(Value::is_null),
            "Model returned a streaming error: {}",
            chunk["error"]
        );
        if let Some(usage) = chunk.get("usage").filter(|v| !v.is_null()) {
            let input = usage["prompt_tokens"].as_u64().unwrap_or(0);
            let output = usage["completion_tokens"].as_u64().unwrap_or(0);
            self.usage = json!({"input_tokens":input, "output_tokens":output, "total_tokens":input.saturating_add(output),
                "input_tokens_details":{"cached_tokens":usage["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0)},
                "output_tokens_details":{"reasoning_tokens":usage["completion_tokens_details"]["reasoning_tokens"].as_u64().unwrap_or(0)}});
        }
        let choices = chunk["choices"]
            .as_array()
            .context("Missing stream choices")?;
        ensure!(
            choices.len() <= 1,
            "Multiple stream choices are unsupported"
        );
        let Some(choice) = choices.first() else {
            return Ok(());
        };
        ensure!(
            self.finish.is_none(),
            "Model sent another choice after completion"
        );
        let delta = &choice["delta"];
        if let Some(text) = delta["reasoning_content"]
            .as_str()
            .or_else(|| delta["reasoning"].as_str())
        {
            self.append_text(text, true)?;
        }
        if let Some(text) = delta["content"].as_str() {
            self.append_text(text, false)?;
        }
        if let Some(calls) = delta.get("tool_calls").filter(|v| !v.is_null()) {
            for value in calls.as_array().context("Invalid stream tool calls")? {
                let index = value["index"]
                    .as_u64()
                    .context("Missing stream tool index")?;
                ensure!(index < MAX_TOOLS as u64, "Too many streamed tool calls");
                let id = value["id"].as_str().unwrap_or("");
                let name = value["function"]["name"].as_str().unwrap_or("");
                let arguments = value["function"]["arguments"].as_str().unwrap_or("");
                self.retain(id.len() + name.len() + arguments.len())?;
                let call = self.calls.entry(index).or_default();
                call.id.push_str(id);
                call.name.push_str(name);
                call.arguments.push_str(arguments);
            }
        }
        if let Some(reason) = choice["finish_reason"].as_str() {
            ensure!(
                matches!(reason, "stop" | "tool_calls" | "length"),
                "Model generation stopped: {reason}"
            );
            self.finish = Some(reason.into());
        }
        Ok(())
    }
    pub fn finish(mut self) -> Result<()> {
        let reason = self
            .finish
            .as_deref()
            .context("Model stream has no finish reason")?;
        let incomplete = reason == "length";
        // Never dispatch truncated tool arguments. A text-only truncated response
        // remains explicitly incomplete and can be handled by the agent.
        ensure!(
            !incomplete || self.calls.is_empty(),
            "Model output limit interrupted a tool call; increase Output tokens"
        );
        // Codex can execute a call as soon as its item is complete. Validate the
        // entire batch first, so a later malformed call cannot leave partially
        // dispatched tools behind a failed response.
        let calls = std::mem::take(&mut self.calls)
            .into_values()
            .map(|call| -> Result<_> {
                let tool = self
                    .tools
                    .iter()
                    .find(|t| t.wire == call.name)
                    .context("Model called an unknown tool")?;
                let arguments: Value = serde_json::from_str(&call.arguments)
                    .context("Model returned malformed tool arguments")?;
                ensure!(
                    arguments.is_object(),
                    "Tool arguments must be a JSON object"
                );
                let input = if tool.custom {
                    arguments["input"]
                        .as_str()
                        .context("Custom tool requires string input")?
                        .to_owned()
                } else {
                    call.arguments
                };
                Ok((tool.clone(), call.id, input))
            })
            .collect::<Result<Vec<_>>>()?;
        for index in 0..self.items.len() {
            let item = &self.items[index];
            let reasoning = item["type"] == "reasoning";
            let part = item[if reasoning { "summary" } else { "content" }][0].clone();
            let mut value =
                json!({"output_index":index, "item_id":item["id"], "text":part["text"]});
            value[if reasoning {
                "summary_index"
            } else {
                "content_index"
            }] = 0.into();
            self.emit(
                if reasoning {
                    "response.reasoning_summary_text.done"
                } else {
                    "response.output_text.done"
                },
                value.clone(),
            )?;
            value.as_object_mut().unwrap().remove("text");
            value["part"] = part;
            self.emit(
                if reasoning {
                    "response.reasoning_summary_part.done"
                } else {
                    "response.content_part.done"
                },
                value,
            )?;
            if !reasoning {
                self.items[index]["status"] = json!(if incomplete {
                    "incomplete"
                } else {
                    "completed"
                });
            }
            self.emit(
                "response.output_item.done",
                json!({"output_index":index, "item":self.items[index]}),
            )?;
        }
        for (tool, call_id, input) in calls {
            let custom = tool.custom;
            let index = self.items.len();
            let id = format!("{}_{}", self.id, index);
            let field = if custom { "input" } else { "arguments" };
            let mut item = json!({"type":if custom {"custom_tool_call"} else {"function_call"}, "id":id, "call_id":if call_id.is_empty() {id.clone()} else {call_id}, "name":tool.name, "status":"in_progress"});
            if let Some(namespace) = &tool.namespace {
                item["namespace"] = namespace.clone().into();
            }
            item[field] = json!("");
            self.emit(
                "response.output_item.added",
                json!({"output_index":index, "item":item}),
            )?;
            let prefix = if custom {
                "response.custom_tool_call_input"
            } else {
                "response.function_call_arguments"
            };
            self.emit(
                &format!("{prefix}.delta"),
                json!({"output_index":index, "item_id":id, "delta":input}),
            )?;
            let mut done = json!({"output_index":index, "item_id":id});
            done[field] = input.clone().into();
            self.emit(&format!("{prefix}.done"), done)?;
            item[field] = input.into();
            item["status"] = json!("completed");
            self.emit(
                "response.output_item.done",
                json!({"output_index":index, "item":item}),
            )?;
            self.items.push(item);
        }
        let status = if incomplete {
            "incomplete"
        } else {
            "completed"
        };
        self.emit(
            &format!("response.{status}"),
            json!({"response":self.response(status)}),
        )
    }
}
