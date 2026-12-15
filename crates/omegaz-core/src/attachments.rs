//! Shared metadata for a user attachment. The desktop layer stores the bytes in the
//! profile's attachment folder; core types (Cowork tasks, chat history) keep this small
//! reference so a conversation or task can be restored without embedding file bytes.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentDto {
    /// Stored file name inside the profile's attachment folder; safe path component.
    pub id: String,
    pub name: String,
    pub path: String,
    pub mime: String,
    /// "file" | "image"
    pub kind: String,
    pub size: u64,
}

impl AttachmentDto {
    pub fn is_image(&self) -> bool {
        self.kind == "image"
    }
}
