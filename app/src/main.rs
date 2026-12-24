#![windows_subsystem = "windows"] // no console window
use chvox::ui::{App, Stage, application, open};

fn main() {
    // Held while running; two copies would talk over each other. It stays out of the closure below,
    // which would let go of it as soon as the window is open.
    let only_copy = std::net::TcpListener::bind(("127.0.0.1", 47653));
    let alone = only_copy.is_ok();
    application().run(move |cx| {
        open(cx, move |cx| {
            if alone {
                App::new(cx)
            } else {
                App::showing(Stage::Elsewhere, cx)
            }
        });
    });
}
