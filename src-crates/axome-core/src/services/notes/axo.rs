//! The note reference and comment tool available in native chats.

use std::{
    fmt::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use ::axo::{HostTool, Scheme, SchemeContext, SchemeUrl, Target};
use async_trait::async_trait;
use axo_agent::{Tool, ToolContext, ToolError, ToolOutput};
use axo_ai::UserBlock;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{flatten, NotesService};
use crate::errors::ApiError;

struct NoteScheme {
    notes: Arc<NotesService>,
    folder: PathBuf,
}

#[async_trait]
impl Scheme for NoteScheme {
    fn name(&self) -> &str {
        "note"
    }

    fn prompt_doc(&self) -> &str {
        "`note://<id>`: a note the user attached from their Notes list; read it. After acting on one, report back with the `note` tool: a comment, with `close: true` when the note is fully dealt with. Notes cannot be listed, searched or edited."
    }

    async fn resolve(&self, url: &SchemeUrl, _: &SchemeContext) -> Result<Target, ToolError> {
        let notes = Arc::clone(&self.notes);
        let folder = self.folder.clone();
        let path = url.path.trim_end_matches('/').to_owned();
        blocking(move || match path.split_once('/') {
            Some((id, name)) => Ok(Target::File {
                path: notes.attachment(&folder, id, name)?,
                writable: false,
            }),
            None => {
                notes.get(&folder, &path)?;
                Ok(Target::Virtual)
            }
        })
        .await
    }

    async fn read(&self, url: &SchemeUrl, _: &SchemeContext) -> Result<String, ToolError> {
        let notes = Arc::clone(&self.notes);
        let folder = self.folder.clone();
        let id = url.path.trim_end_matches('/').to_owned();
        blocking(move || notes.render(&folder, &id)).await
    }
}

struct NoteTool {
    notes: Arc<NotesService>,
    folder: PathBuf,
    session_id: String,
    parameters: Value,
}

#[derive(Deserialize)]
struct CommentRequest {
    id: String,
    comment: String,
    #[serde(default)]
    close: bool,
}

#[async_trait]
impl Tool for NoteTool {
    fn name(&self) -> &str {
        "note"
    }

    fn description(&self) -> &str {
        "Leave a comment on a note the user attached (note://<id>), saying what you found or did. Set close to true only when the note is fully dealt with; that archives it. Leave it open when work remains."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    async fn execute(&self, cx: ToolContext) -> Result<ToolOutput, ToolError> {
        let CommentRequest { id, comment, close } =
            serde_json::from_value(Value::Object(cx.call.arguments.clone()))
                .map_err(|error| ToolError(error.to_string()))?;
        let notes = Arc::clone(&self.notes);
        let folder = self.folder.clone();
        let session_id = self.session_id.clone();
        blocking(move || {
            if cx.cancel.is_cancelled() {
                return Err(ApiError::Internal("Note comment cancelled".into()));
            }
            let id = id.strip_prefix("note://").unwrap_or(&id);
            let note = notes.comment(&folder, id, &comment, close, Some(&session_id))?;
            let text = if close {
                format!("Commented on and closed note {id}.")
            } else {
                format!("Commented on note {id}.")
            };
            Ok(ToolOutput {
                content: vec![UserBlock::Text { text }],
                details: Some(json!({ "noteId": note.id, "title": note.title, "closed": close })),
                ..ToolOutput::default()
            })
        })
        .await
    }
}

impl NotesService {
    pub(crate) fn host_tools(self: &Arc<Self>, folder: &Path) -> Vec<HostTool> {
        let notes = Arc::clone(self);
        let folder = folder.to_owned();
        vec![HostTool::deferred(Arc::new(move |session_tools| {
            Arc::new(NoteTool {
                notes: Arc::clone(&notes),
                folder: folder.clone(),
                session_id: session_tools.schemes.context().session_id.clone(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "The note's id, from its note://<id> reference." },
                        "comment": { "type": "string" },
                        "close": { "type": "boolean", "default": false }
                    },
                    "required": ["id", "comment"],
                    "additionalProperties": false
                }),
            })
        }))]
    }

    pub(crate) fn scheme(self: &Arc<Self>, folder: &Path) -> Arc<dyn Scheme> {
        Arc::new(NoteScheme {
            notes: Arc::clone(self),
            folder: folder.to_owned(),
        })
    }

    fn render(&self, folder: &Path, id: &str) -> Result<String, ApiError> {
        let note = self.get(folder, id)?;
        let status = if note.archived { "archived" } else { "open" };
        let mut output = format!("Note {id} ({status})\n");
        if !note.tags.is_empty() {
            output.push_str("Tags:");
            for tag in note.tags {
                write!(output, " #{tag}").unwrap();
            }
            output.push('\n');
        }
        output.push('\n');
        output.push_str(&flatten(&note.parts, |body, path| {
            if path.chars().any(char::is_whitespace) {
                write!(body, "@\"{path}\"").unwrap();
            } else {
                write!(body, "@{path}").unwrap();
            }
        }));
        if !note.comments.is_empty() {
            output.push_str("\n\nComments:");
            for comment in note.comments {
                let closed = if comment.closed {
                    " (closed the note)"
                } else {
                    ""
                };
                write!(
                    output,
                    "\n- {}{closed}: {}",
                    comment.created_at, comment.text
                )
                .unwrap();
            }
        }
        write!(output, "\n\nReport back with the `note` tool: {{\"id\": \"{id}\", \"comment\": \"...\", \"close\": true|false}}.").unwrap();
        Ok(output)
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ToolError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| ToolError(error.to_string()))?
        .map_err(|error| ToolError(error.to_string()))
}
