//! The MCP end of the control socket.
//!
//! An agent's MCP client starts `inboxctl-cli mcp`, which carries each
//! JSON-RPC line from its standard input to the window's socket as
//! `mcp <json>` and the answer back. The server itself runs here, on the
//! socket's connection thread, so it reads and writes the store the way
//! the window's own workers do and never holds the window up.
//!
//! What an agent may read is decided by passphrases ([`passphrases`]);
//! what each tool does is in [`tools`].

pub mod passphrases;
pub mod tools;

use serde_json::{Value, json};

/// The revision of the Model Context Protocol this server answers as.
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// JSON-RPC's code for a method the server does not have.
const METHOD_NOT_FOUND: i64 = -32601;

/// JSON-RPC's code for a message that is not a request.
const INVALID_REQUEST: i64 = -32600;

/// JSON-RPC's code for a request whose parameters are wrong.
const INVALID_PARAMS: i64 = -32602;

/// What the server tells an agent about itself when it connects.
const INSTRUCTIONS: &str = "inboxctl reads and writes the user's mail. \
Listing or changing messages needs one or more passphrases from the user; each passphrase shows \
only the mail its search finds, and together they show what any of them shows. A passphrase may show a \
message without letting you read its attachments. A passphrase may stop working 30 minutes after \
its first use; ask the user for a new one then. Folders, identities, settings files and drafts \
need no passphrase. send_drafts leaves drafts for the user to send. The drafts you wrote are \
always listed and readable, with or without a passphrase. Every tool that acts on messages or \
drafts takes a list: act on all of them in one call.";

/// One answered message, and whether answering it wrote mail.
#[derive(Debug)]
pub struct Answer {
    /// The JSON-RPC response; `Null` for a notification, which is not
    /// answered.
    pub reply: Value,
    pub mail_changed: bool,
}

impl Answer {
    fn to(reply: Value) -> Self {
        Answer { reply, mail_changed: false }
    }
}

/// Answers one JSON-RPC message.
pub fn handle(message: &str) -> Answer {
    let request: Value = match serde_json::from_str(message) {
        Ok(request) => request,
        Err(error) => return Answer::to(error_response(Value::Null, INVALID_REQUEST, &error.to_string())),
    };
    let id = request.get("id").cloned();
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return Answer::to(error_response(id.unwrap_or(Value::Null), INVALID_REQUEST, "the message names no method"));
    };
    // A notification asks for no answer, and gets none.
    let Some(id) = id else {
        return Answer::to(Value::Null);
    };
    match method {
        "initialize" => Answer::to(result(
            id,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "inboxctl",
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "instructions": INSTRUCTIONS,
            }),
        )),
        "ping" => Answer::to(result(id, json!({}))),
        "tools/list" => Answer::to(result(id, json!({ "tools": tools::list() }))),
        "tools/call" => {
            let params = request.get("params").cloned().unwrap_or(Value::Null);
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Answer::to(error_response(id, INVALID_PARAMS, "tools/call names no tool"));
            };
            let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match tools::call(name, &arguments) {
                Ok(outcome) => Answer {
                    reply: result(
                        id,
                        json!({
                            "content": [{ "type": "text", "text": outcome.value.to_string() }],
                            "structuredContent": outcome.value,
                            "isError": false,
                        }),
                    ),
                    mail_changed: outcome.mail_changed,
                },
                // A tool that fails is a result the agent reads, not a
                // protocol error: the call itself was well formed.
                Err(error) => Answer::to(result(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": error }],
                        "isError": true,
                    }),
                )),
            }
        }
        other => Answer::to(error_response(
            id,
            METHOD_NOT_FOUND,
            &format!("the inboxctl MCP server has no `{other}`"),
        )),
    }
}

/// JSON-RPC's code for a server-side failure: here, a window that is not
/// there to answer.
const SERVER_ERROR: i64 = -32000;

/// Carries MCP messages between an agent's client and the window: each
/// line of `input` is one JSON-RPC message, handed to `send`, and each
/// answer is written to `output` as one line. A notification's empty
/// answer writes nothing.
///
/// A message the window could not answer — it is not running, or it went
/// away — is answered here with that reason, so the client hears why
/// instead of waiting. The next line tries again: a window started after
/// the client is found then.
pub fn relay(
    input: impl std::io::BufRead,
    output: &mut impl std::io::Write,
    send: &mut dyn FnMut(&str) -> Result<Value, String>,
) -> std::io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let answer = match send(&line) {
            Ok(answer) => answer,
            Err(reason) => {
                let id = serde_json::from_str::<Value>(&line).ok().and_then(|message| message.get("id").cloned());
                match id {
                    Some(id) => error_response(id, SERVER_ERROR, &reason),
                    None => Value::Null,
                }
            }
        };
        if !answer.is_null() {
            writeln!(output, "{answer}")?;
            output.flush()?;
        }
    }
    Ok(())
}

fn result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_handshake_is_answered_with_the_tools() {
        let answer = handle(r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#).reply;
        assert_eq!(answer["id"], 1);
        assert_eq!(answer["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(answer["result"]["serverInfo"]["name"], "inboxctl");

        let tools = handle(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).reply;
        assert!(!tools["result"]["tools"].as_array().expect("a list").is_empty());
    }

    #[test]
    fn a_notification_gets_no_answer() {
        let answer = handle(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        assert_eq!(answer.reply, Value::Null);
        assert!(!answer.mail_changed);
    }

    #[test]
    fn a_method_the_server_does_not_have_is_refused_by_its_name() {
        let answer = handle(r#"{"jsonrpc":"2.0","id":7,"method":"resources/list"}"#).reply;
        assert_eq!(answer["id"], 7);
        assert_eq!(answer["error"]["code"], METHOD_NOT_FOUND);
        let message = answer["error"]["message"].as_str().expect("a message");
        assert!(message.contains("resources/list"), "{message}");
    }

    #[test]
    fn a_tool_the_server_does_not_have_is_a_failed_call() {
        let answer = handle(r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"send_everything"}}"#);
        assert_eq!(answer.reply["result"]["isError"], true);
        assert!(!answer.mail_changed);
    }

    #[test]
    fn the_relay_writes_one_line_per_answer_and_none_for_a_notification() {
        let input = "{\"id\":1,\"method\":\"ping\"}\n\n{\"method\":\"notifications/initialized\"}\n";
        let mut output = Vec::new();
        relay(input.as_bytes(), &mut output, &mut |line| Ok(handle(line).reply)).expect("relays");
        let written = String::from_utf8(output).expect("text");
        assert_eq!(written.lines().count(), 1, "{written}");
        let answer: Value = serde_json::from_str(written.trim()).expect("json");
        assert_eq!(answer["id"], 1);
    }

    #[test]
    fn a_window_that_does_not_answer_is_reported_to_the_request_that_asked() {
        let input = "{\"id\":4,\"method\":\"tools/list\"}\n{\"method\":\"notifications/initialized\"}\n";
        let mut output = Vec::new();
        relay(input.as_bytes(), &mut output, &mut |_| Err("inboxctl is not running".into())).expect("relays");
        let written = String::from_utf8(output).expect("text");
        assert_eq!(written.lines().count(), 1, "{written}");
        let answer: Value = serde_json::from_str(written.trim()).expect("json");
        assert_eq!(answer["id"], 4);
        assert_eq!(answer["error"]["code"], SERVER_ERROR);
    }

    #[test]
    fn a_message_that_is_not_a_request_is_refused_without_an_id() {
        let broken = handle("{not json").reply;
        assert_eq!(broken["error"]["code"], INVALID_REQUEST);
        assert_eq!(broken["id"], Value::Null);

        let methodless = handle(r#"{"jsonrpc":"2.0","id":3}"#).reply;
        assert_eq!(methodless["error"]["code"], INVALID_REQUEST);
        assert_eq!(methodless["id"], 3);
    }
}
