use super::super::inference::{Profile, Thinking};
use super::*;

fn tools() -> Value {
    json!([
        {"type":"function", "name":"read", "parameters":{"type":"object"}},
        {"type":"namespace", "name":"files", "tools":[
            {"type":"custom", "name":"apply_patch", "format":{"type":"grammar", "definition":"patch grammar"}}
        ]}
    ])
}
fn request() -> Value {
    json!({"model":"colibri", "input":"Edit the file", "stream":true, "tools":tools()})
}
fn events(bytes: &[u8]) -> Vec<Value> {
    std::str::from_utf8(bytes)
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|value| serde_json::from_str(value).unwrap())
        .collect()
}
fn stream(chunks: &[Value], end: bool) -> String {
    let mut result = String::new();
    for chunk in chunks {
        result.push_str(&format!("data: {chunk}\r\n\r\n"));
    }
    if end {
        result.push_str("data: [DONE]\n\n");
    }
    result
}

#[test]
fn responses_keep_history_images_tools_and_captured_token_limits() {
    let body = json!({"model":"colibri", "stream":true, "instructions":"Rules", "tools":tools(),
    "max_output_tokens":8000, "tool_choice":{"type":"custom", "namespace":"files", "name":"apply_patch"},
    "input":[
        {"role":"developer", "content":[{"type":"input_text", "text":"More rules"}]},
        {"role":"user", "content":[{"type":"input_text", "text":"Fix"}, {"type":"input_image", "image_url":"data:image/png;base64,AA=="}]},
        {"type":"custom_tool_call", "namespace":"files", "name":"apply_patch", "call_id":"c1", "input":"patch"},
        {"type":"custom_tool_call_output", "call_id":"c1", "output":"Applied"}
    ]});
    let p = Profile {
        colibri_thinking: Thinking::On,
        ..Default::default()
    };
    let converted = translate(body, &p).unwrap();
    assert_eq!(converted.body["max_tokens"], 4096);
    assert_eq!(
        converted.body["messages"][0]["content"],
        "Rules\n\nMore rules"
    );
    assert_eq!(
        converted.body["messages"][1]["content"][1]["image_url"]["url"],
        "data:image/png;base64,AA=="
    );
    assert_eq!(
        converted.body["messages"][2]["tool_calls"][0]["function"]["arguments"],
        "{\"input\":\"patch\"}"
    );
    assert_eq!(converted.body["messages"][3]["tool_call_id"], "c1");
    assert_eq!(
        converted.body["tool_choice"]["function"]["name"],
        "rode_tool_1"
    );
    assert_eq!(
        converted.body["chat_template_kwargs"]["enable_thinking"],
        true
    );
}

#[test]
fn unsupported_responses_never_silently_drop_tools_or_history() {
    for (field, value) in [
        ("stream", json!(false)),
        ("previous_response_id", json!("old")),
        ("tools", json!([{"type":"web_search", "name":"search"}])),
        ("input", json!([{"type":"item_reference", "id":"old"}])),
        (
            "input",
            json!([{"role":"user", "content":[{"type":"input_image", "image_url":"https://example.com/image.png"}]}]),
        ),
        ("max_output_tokens", json!(-1)),
    ] {
        let mut r = request();
        r[field] = value;
        assert!(translate(r, &Profile::default()).is_err(), "{field}");
    }
}

#[test]
fn retired_tools_remain_history_without_becoming_callable_again() {
    let mut body = request();
    body["input"] = json!([
        {"type":"function_call", "name":"retired", "call_id":"old", "arguments":"{}"},
        {"type":"function_call_output", "call_id":"old", "output":"Earlier result"}
    ]);
    let request = translate(body, &Profile::default()).unwrap();
    let name = &request.body["messages"][0]["tool_calls"][0]["function"]["name"];
    assert_eq!(name, "rode_history_0");
    assert!(request.tools.iter().all(|tool| tool.name != "retired"));
    assert!(
        request.body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tool| &tool["function"]["name"] != name)
    );
}

#[test]
fn fragmented_streams_preserve_text_reasoning_usage_and_named_custom_calls() {
    let chunks = [
        json!({"choices":[{"delta":{"reasoning_content":"Consider"}, "finish_reason":null}]}),
        json!({"choices":[{"delta":{"content":"Done"}, "finish_reason":null}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"rode_", "arguments":"{\"input\":"}}]}, "finish_reason":null}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"tool_1", "arguments":"\"patch\"}"}}]}, "finish_reason":"tool_calls"}]}),
        json!({"choices":[], "usage":{"prompt_tokens":12, "completion_tokens":9}}),
    ];
    let input = stream(&chunks, true);
    // Read one byte at a time, independently of JSON, UTF-8 and HTTP boundaries.
    struct Fragment<'a>(&'a [u8]);
    impl Read for Fragment<'_> {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() || out.is_empty() {
                return Ok(0);
            }
            out[0] = self.0[0];
            self.0 = &self.0[1..];
            Ok(1)
        }
    }
    let mut output = vec![];
    forward(
        Fragment(input.as_bytes()),
        &mut output,
        translate(request(), &Profile::default()).unwrap(),
        "colibri",
    )
    .unwrap();
    let events = events(&output);
    for (i, event) in events.iter().enumerate() {
        assert_eq!(event["sequence_number"], i);
    }
    let response = &events.last().unwrap()["response"];
    assert_eq!(response["status"], "completed");
    assert_eq!(response["output"][0]["summary"][0]["text"], "Consider");
    assert_eq!(response["output"][1]["content"][0]["text"], "Done");
    assert_eq!(response["output"][2]["name"], "apply_patch");
    assert_eq!(response["output"][2]["namespace"], "files");
    assert_eq!(response["output"][2]["input"], "patch");
    assert_eq!(response["usage"]["total_tokens"], 21);
    // The returned call can be replayed with its result on the next turn.
    let mut next = request();
    next["input"] = json!([response["output"][2], {"type":"custom_tool_call_output", "call_id":"c1", "output":"ok"}]);
    assert_eq!(
        translate(next, &Profile::default()).unwrap().body["messages"][1]["content"],
        "ok"
    );
}

#[test]
fn broken_or_truncated_tool_streams_never_report_success() {
    for (chunk, done) in [
        (
            json!({"choices":[{"delta":{"content":"partial"}, "finish_reason":null}]}),
            false,
        ),
        (
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"rode_tool_0", "arguments":"{"}}]}, "finish_reason":"length"}]}),
            true,
        ),
        (
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"unknown", "arguments":"{}"}}]}, "finish_reason":"tool_calls"}]}),
            true,
        ),
    ] {
        let input = stream(&[chunk], done);
        let mut output = vec![];
        assert!(
            forward(
                input.as_bytes(),
                &mut output,
                translate(request(), &Profile::default()).unwrap(),
                "colibri"
            )
            .is_err()
        );
        assert!(
            !events(&output)
                .iter()
                .any(|e| e["type"] == "response.completed")
        );
    }
}

#[test]
fn invalid_tool_batches_never_release_an_earlier_valid_call() {
    for (name, arguments) in [
        ("unknown", "{}"),
        ("rode_tool_0", "{"),
        ("rode_tool_0", "null"),
        ("rode_tool_1", "{}"),
    ] {
        let input = stream(
            &[json!({"choices":[{"delta":{"tool_calls":[
                {"index":0, "id":"first", "function":{"name":"rode_tool_0", "arguments":"{}"}},
                {"index":1, "id":"second", "function":{"name":name, "arguments":arguments}}
            ]}, "finish_reason":"tool_calls"}]})],
            true,
        );
        let mut output = vec![];
        assert!(
            forward(
                input.as_bytes(),
                &mut output,
                translate(request(), &Profile::default()).unwrap(),
                "colibri"
            )
            .is_err()
        );
        assert!(
            events(&output).iter().all(|event| {
                event["type"] != "response.output_item.added"
                    && event["type"] != "response.output_item.done"
                    && event["type"] != "response.completed"
            }),
            "An invalid batch released an executable tool call: {name} {arguments}"
        );
    }
}

#[test]
fn closed_consumers_stop_forwarding() {
    struct Closed;
    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    assert!(
        forward(
            &b""[..],
            &mut Closed,
            translate(request(), &Profile::default()).unwrap(),
            "colibri"
        )
        .is_err()
    );
}
