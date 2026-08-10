#[path = "../src/app.rs"]
mod app;
#[path = "../src/client.rs"]
mod client;
#[path = "../src/model.rs"]
mod model;

use app::{App, Screen};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[test]
fn deploy_creates_an_immutable_compiler_backed_snapshot() -> anyhow::Result<()> {
    let mut app = App::demo();
    app.screen = Screen::Subsystems;
    app.key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE))?;
    assert_eq!(app.deployments.len(), 1);
    assert!(app.deployments[0].source_digest.starts_with("blake3:"));
    assert!(app.deployments[0].manifest_digest.starts_with("blake3:"));
    assert_eq!(app.screen, Screen::Deployments);
    Ok(())
}

#[test]
fn runtime_controls_are_not_part_of_the_command_surface() {
    let app = App::demo();
    assert!(app.status.contains("nothing here is part of runtime"));
}
