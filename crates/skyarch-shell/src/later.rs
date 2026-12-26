//! Work that takes a while, off the main loop.

use std::rc::Rc;

use gtk::{gio, glib};

/// Says what came of the last thing asked; an error when true.
pub type Say = Rc<dyn Fn(&str, bool)>;

/// Runs `work` off the main loop (the daemon may take a while), then `then` with its result on it.
pub fn later<R: Send + 'static>(
    work: impl FnOnce() -> Result<R, String> + Send + 'static,
    then: impl FnOnce(Result<R, String>) + 'static,
) {
    let handle = gio::spawn_blocking(work);
    glib::spawn_future_local(async move {
        let result = handle
            .await
            .unwrap_or_else(|_| Err("the call to the agent failed".to_owned()));
        then(result);
    });
}
