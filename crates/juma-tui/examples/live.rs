fn main() -> std::io::Result<()> {
    juma_tui::term::run_demo(env!("CARGO_PKG_VERSION"), juma_tui::theme::from_env())
}
