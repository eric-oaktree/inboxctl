//! MessagePack-RPC over a child process's pipes, which is all Neovim's
//! `--embed` protocol is: four array shapes, no schema, no framing beyond
//! MessagePack's own.
//!
//! Written here because the crates that speak it bring an async runtime,
//! and this program has none: the child is one process on one pipe, read
//! by one thread.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use rmpv::Value;

/// A message from the child.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// `[2, method, params]`: nothing is expected back.
    Notification { method: String, params: Vec<Value> },
    /// `[1, id, error, result]`: an answer to something sent.
    Response {
        id: u32,
        error: Value,
        result: Value,
    },
    /// `[0, id, method, params]`: the child asking, which nothing here
    /// answers; it is reported so the caller can decline.
    Request {
        id: u32,
        method: String,
        params: Vec<Value>,
    },
}

/// Decodes one message. `None` for a value that is not one of the four
/// shapes, which a well-behaved child never sends.
pub fn decode(value: Value) -> Option<Incoming> {
    let Value::Array(parts) = value else {
        return None;
    };
    match parts.first()?.as_u64()? {
        0 => Some(Incoming::Request {
            id: parts.get(1)?.as_u64()? as u32,
            method: parts.get(2)?.as_str()?.to_string(),
            params: array(parts.get(3)?),
        }),
        1 => Some(Incoming::Response {
            id: parts.get(1)?.as_u64()? as u32,
            error: parts.get(2)?.clone(),
            result: parts.get(3)?.clone(),
        }),
        2 => Some(Incoming::Notification {
            method: parts.get(1)?.as_str()?.to_string(),
            params: array(parts.get(2)?),
        }),
        _ => None,
    }
}

fn array(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items.clone(),
        other => vec![other.clone()],
    }
}

/// Encodes `[0, id, method, params]`.
pub fn encode_request(id: u32, method: &str, params: Vec<Value>) -> Vec<u8> {
    let message = Value::Array(vec![
        Value::from(0),
        Value::from(id),
        Value::from(method),
        Value::Array(params),
    ]);
    let mut out = Vec::new();
    // Writing to a `Vec` cannot fail.
    rmpv::encode::write_value(&mut out, &message).expect("encode to memory");
    out
}

/// The writing half: hands out request ids and holds the answers callers
/// are waiting for.
pub struct Client<W: Write> {
    writer: W,
    next_id: Arc<AtomicU32>,
    waiting: Waiting,
}

/// Answers, by the id of the request that asked for them.
type Waiting = Arc<Mutex<HashMap<u32, Sender<Result<Value, Value>>>>>;

impl<W: Write> Client<W> {
    pub fn new(writer: W) -> Self {
        Client {
            writer,
            next_id: Arc::new(AtomicU32::new(1)),
            waiting: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn reject(&mut self, id: u32, message: &str) -> std::io::Result<()> {
        let value = Value::Array(vec![
            Value::from(1),
            Value::from(id),
            Value::Array(vec![Value::from(0), Value::from(message)]),
            Value::Nil,
        ]);
        rmpv::encode::write_value(&mut self.writer, &value).map_err(std::io::Error::other)?;
        self.writer.flush()
    }

    pub fn request(
        &mut self,
        method: &str,
        params: Vec<Value>,
    ) -> std::io::Result<std::sync::mpsc::Receiver<Result<Value, Value>>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = std::sync::mpsc::channel();
        self.waiting.lock().expect("waiting answers").insert(id, tx);
        if let Err(error) = self
            .writer
            .write_all(&encode_request(id, method, params))
            .and_then(|()| self.writer.flush())
        {
            self.waiting.lock().expect("waiting answers").remove(&id);
            return Err(error);
        }
        Ok(rx)
    }

    /// The table the reading half posts answers into.
    pub fn waiting(&self) -> Waiting {
        self.waiting.clone()
    }

    /// Sends a request and answers with the id it was sent under, so a
    /// caller reading the pipe itself can recognize the reply. Neovim
    /// answers every request; an answer nobody recognizes is dropped.
    pub fn notify(&mut self, method: &str, params: Vec<Value>) -> std::io::Result<u32> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.writer.write_all(&encode_request(id, method, params))?;
        self.writer.flush()?;
        Ok(id)
    }
}

/// Reads messages until the pipe closes, posting answers to whoever asked
/// and handing every notification to `on_notification`. An answer nobody
/// is waiting on goes to `on_notification` too, as a `Response`: the
/// reading thread is the one that asked for it, and it cannot wait on
/// itself.
pub fn read_loop<R: Read>(reader: R, waiting: Waiting, mut on_message: impl FnMut(Incoming)) {
    let mut reader = std::io::BufReader::new(reader);
    while let Ok(value) = rmpv::decode::read_value(&mut reader) {
        match decode(value) {
            Some(Incoming::Response { id, error, result }) => {
                let sender = waiting.lock().expect("waiting answers").remove(&id);
                match sender {
                    Some(sender) => {
                        let answer = if error.is_nil() {
                            Ok(result.clone())
                        } else {
                            Err(error.clone())
                        };
                        let _ = sender.send(answer);
                        if !error.is_nil() {
                            on_message(Incoming::Response { id, error, result });
                        }
                    }
                    None => on_message(Incoming::Response { id, error, result }),
                }
            }
            Some(message) => on_message(message),
            None => {}
        }
    }
    waiting.lock().expect("waiting answers").clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn a_notification_carries_its_method_and_arguments() {
        let message = Value::Array(vec![
            Value::from(2),
            Value::from("redraw"),
            Value::Array(vec![Value::from("flush")]),
        ]);
        assert_eq!(
            decode(message),
            Some(Incoming::Notification {
                method: "redraw".to_string(),
                params: vec![Value::from("flush")],
            })
        );
    }

    #[test]
    fn a_response_separates_the_answer_from_the_error() {
        let message = Value::Array(vec![
            Value::from(1),
            Value::from(7),
            Value::Nil,
            Value::from("ok"),
        ]);
        assert_eq!(
            decode(message),
            Some(Incoming::Response {
                id: 7,
                error: Value::Nil,
                result: Value::from("ok"),
            })
        );
    }

    #[test]
    fn a_value_that_is_not_a_message_is_refused_rather_than_guessed_at() {
        assert_eq!(decode(Value::from(3)), None);
        assert_eq!(
            decode(Value::Array(vec![Value::from(9), Value::from(1)])),
            None
        );
    }

    #[test]
    fn an_encoded_request_decodes_back_to_what_was_asked() {
        let bytes = encode_request(4, "nvim_input", vec![Value::from("<esc>")]);
        let decoded = rmpv::decode::read_value(&mut bytes.as_slice()).expect("decode");
        assert_eq!(
            decode(decoded),
            Some(Incoming::Request {
                id: 4,
                method: "nvim_input".to_string(),
                params: vec![Value::from("<esc>")],
            })
        );
    }

    #[test]
    fn each_message_sent_takes_an_id_of_its_own() {
        let mut client = Client::new(Vec::new());
        client.notify("a", vec![]).expect("send");
        client.notify("b", vec![]).expect("send");
        let ids: Vec<u32> = {
            let mut reader = client.writer.as_slice();
            let mut ids = Vec::new();
            while let Ok(value) = rmpv::decode::read_value(&mut reader) {
                if let Some(Incoming::Request { id, .. }) = decode(value) {
                    ids.push(id);
                }
            }
            ids
        };
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
    }

    /// The reading half posts answers into the table whoever asked left a
    /// channel in.
    fn answer_for(id: u32) -> (Waiting, std::sync::mpsc::Receiver<Result<Value, Value>>) {
        let (tx, rx) = channel();
        let waiting: Waiting = Arc::new(Mutex::new(HashMap::new()));
        waiting.lock().expect("waiting").insert(id, tx);
        (waiting, rx)
    }

    #[test]
    fn an_answer_reaches_the_caller_that_asked_for_it() {
        let (waiting, answer) = answer_for(1);
        let reply = Value::Array(vec![
            Value::from(1),
            Value::from(1),
            Value::Nil,
            Value::from(42),
        ]);
        let mut bytes = Vec::new();
        rmpv::encode::write_value(&mut bytes, &reply).expect("encode");
        read_loop(bytes.as_slice(), waiting, |_| {});
        assert_eq!(answer.recv().expect("answer"), Ok(Value::from(42)));
    }

    #[test]
    fn an_error_comes_back_as_one_rather_than_as_an_answer() {
        let (waiting, answer) = answer_for(1);
        let reply = Value::Array(vec![
            Value::from(1),
            Value::from(1),
            Value::from("no such function"),
            Value::Nil,
        ]);
        let mut bytes = Vec::new();
        rmpv::encode::write_value(&mut bytes, &reply).expect("encode");
        read_loop(bytes.as_slice(), waiting, |_| {});
        assert_eq!(
            answer.recv().expect("answer"),
            Err(Value::from("no such function"))
        );
    }
}
