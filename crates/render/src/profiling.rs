use tracy_client::{Client, Span};

/// Starts the local Tracy client for this process.
pub fn start() {
    let _ = Client::start();
}

/// Returns whether a collector is connected to this process's Tracy client.
pub fn is_connected() -> bool {
    Client::is_connected()
}

pub(crate) fn scene_frame() -> Option<Span> {
    if !is_connected() {
        return None;
    }
    Client::running()
        .map(|client| client.span(tracy_client::span_location!("oh-render::scene_frame"), 0))
}
