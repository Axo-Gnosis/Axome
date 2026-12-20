pub use axome_protocol::errors::*;

/// A chat archive over the copy cap, refused by the packing side and by the receiving side.
pub fn chat_too_large_to_copy(size: u64) -> ApiError {
    ApiError::InvalidArgument(format!(
        "This chat's files are too large to copy ({size}). Remove large files from its scratch folder first."
    ))
}
