//! A chat turn's supervisor is the only writer to its native input stream.
//! Persist the attempted delivery before sending so an interrupted process cannot replay it.
use anyhow::Result;
use serde_json::{Value, json};
use std::{fs::File, io::ErrorKind, path::Path};

pub const OFFER: &str = "chat-input.json";
pub const RECEIPT: &str = "chat-input-receipt.json";

pub fn read(dir: &Path, name: &str) -> Result<Option<Value>> {
    match File::open(dir.join(name)) {
        Ok(file) => Ok(Some(serde_json::from_reader(file)?)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub fn record(dir: &Path, id: &str, state: &str, session: &str, turn: &str) -> Result<()> {
    crate::supervisor::write_json(
        &dir.join(RECEIPT),
        &json!({
            "id":id, "state":state, "session":session, "turn":turn
        }),
    )
}
