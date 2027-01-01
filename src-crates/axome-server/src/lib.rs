#![recursion_limit = "256"]

pub mod auth;
mod chat_stream;
mod chat_transfer;
pub mod config;
mod context;
mod coordinator;
mod dispatch;
pub mod endpoint;
mod events;
mod file_stream;
mod folders;
mod instance;
mod inventory;
mod lsp_stream;
mod machines;
mod membership;
mod network;
mod open;
pub mod pairing;
mod peer;
mod pty_stream;
mod route;
mod runs;
mod server;
mod session;
mod share;
mod stream;
#[cfg(test)]
mod test_future {
    use std::{future::Future, pin::Pin, task::Poll};

    pub async fn pending(future: &mut (impl Future + Unpin)) -> bool {
        std::future::poll_fn(|cx| Poll::Ready(Pin::new(&mut *future).poll(cx).is_pending())).await
    }
}
#[cfg(test)]
pub(crate) mod test_support;
mod tray;
mod web;

pub use instance::AlreadyRunning;
pub use server::{serve, ServeOptions, ServerHandle};
pub use web::WebHeartbeat;
