//! What onod and the worker say to each other on the history connection.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// From the worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HistoryRequest {
    Read(HistoryRead),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct HistoryRead {
    pub id: String,
    pub reader: HistoryReader,
    pub session: String,
    pub turn: Option<String>,
    pub from: HistoryEnd,
    pub cursor: Option<String>,
    pub limit: u32,
}

/// From onod.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HistoryReply {
    // First on a connection, and again after each change. Who may read this host's
    // transcripts. onod checks it for each read, whatever the worker made of it.
    Hello {
        viewer: bool,
        mcp: bool,
    },
    Page {
        id: String,
        items: Vec<HistoryItem>,
        cursor: Option<String>,
        partial: bool,
    },
    Refuse {
        id: String,
        reason: HistoryRefusal,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum HistoryReader {
    Viewer,
    Mcp,
}

/// Which end the first page is from. Inside a page the order is always that of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum HistoryEnd {
    Start,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum HistoryRefusal {
    // Four reads are running already.
    Busy,
    // The turn runs, or ended a moment ago and its end is not on disk.
    Pending,
    // Nothing proves which text is this turn's.
    TurnUnmapped,
    StaleCursor,
    // The person does not export transcripts to this kind of reader.
    Denied,
    // No transcript, or one in a format that onod does not know.
    Unsupported,
    // A limit was reached before anything was proven.
    TooLarge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct HistoryItem {
    /// Stays the same from read to read.
    pub id: String,
    /// Only if it is proven that the item is of this turn.
    pub turn: Option<String>,
    /// The message that onod delivered, on its prompt.
    pub message: Option<String>,
    #[serde(flatten)]
    pub content: HistoryContent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HistoryContent {
    User { text: String, truncated: bool },
    Assistant { text: String, truncated: bool },
    Tool { name: String, status: ToolStatus },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Ok,
    Error,
    Unknown,
}
