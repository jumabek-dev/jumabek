// The cockpit in your own terminal, playing the scripted demo (demo data).
//   cargo run -p juma-tui --example live
//   JUMA_THEME=light cargo run -p juma-tui --example live
// Resize the window: panels fold away, F1..F4 and ctrl-k bring them back.
// Leave with ctrl-c.
fn main() -> std::io::Result<()> {
    juma_tui::term::run_demo(env!("CARGO_PKG_VERSION"), juma_tui::theme::from_env())
}
