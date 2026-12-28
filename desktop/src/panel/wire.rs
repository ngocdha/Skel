//! What passes between the window and `skel-panel`, once in each direction, as JSON.

use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

/// The most bytes of JSON that a script may return.
pub const MOST_SAID: usize = 16 << 10;

#[derive(Serialize, Deserialize)]
pub struct Input {
    pub script: String,
    pub sees: Value,
}

/// What the script returned, or why there is nothing.
pub type Outcome = Result<Value, String>;
