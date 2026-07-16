use std::io::{self, Write};

pub mod account;
pub mod device;
pub mod friend;
pub mod hub_key;
pub mod room;
pub mod store;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputMode {
    json: bool,
}

impl OutputMode {
    #[must_use]
    pub const fn new(json: bool) -> Self {
        Self { json }
    }

    #[must_use]
    pub const fn is_json(self) -> bool {
        self.json
    }
}

pub fn write_json(value: &serde_json::Value) -> Result<(), serde_json::Error> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    serde_json::to_writer(&mut output, value)?;
    writeln!(output).map_err(serde_json::Error::io)
}

fn encode_id(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}
