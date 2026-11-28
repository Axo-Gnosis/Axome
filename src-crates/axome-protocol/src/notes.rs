use crate::chat::ChatPart;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum NoteColor {
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NoteComment {
    pub id: i64,
    pub text: String,
    /// This comment closed the note.
    pub closed: bool,
    pub session_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: String,
    /// Derived from the body, never stored.
    pub title: String,
    pub parts: Vec<ChatPart>,
    pub tags: Vec<String>,
    pub color: Option<NoteColor>,
    pub pinned: bool,
    pub archived: bool,
    /// Archived by axo's closing comment rather than by the user.
    pub closed_by_axo: bool,
    /// Oldest first; the card shows the last one.
    pub comments: Vec<NoteComment>,
    pub created_at: String,
    pub updated_at: String,
}

/// What the user edits. `id: None` creates the note.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NoteInput {
    pub id: Option<String>,
    pub parts: Vec<ChatPart>,
    pub tags: Vec<String>,
    pub color: Option<NoteColor>,
    pub pinned: bool,
}

/// A committed save. `cleanup_warning` reports stray attachment files the
/// commit left behind; the note itself is saved either way.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NoteSaved {
    pub note: Note,
    pub cleanup_warning: Option<String>,
}

/// A committed delete; see [`NoteSaved::cleanup_warning`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NoteDeleted {
    pub cleanup_warning: Option<String>,
}
