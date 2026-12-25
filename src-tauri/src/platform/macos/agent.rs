//! In place of `agent/`, whose pipe is Windows code: AI agents can't get captures on macOS yet. The
//! page hides the setting, and nothing listens for `snapter-cli`.

pub mod server {
    use tauri::AppHandle;

    use crate::error::AppResult;
    use crate::pixels::Pixels;

    /// Pictures the page draws for AI agents: none.
    #[derive(Default)]
    pub struct Drawings;

    impl Drawings {
        pub fn page_is_ready(&self) {}

        pub fn answer(&self, _number: u64, _image: AppResult<Pixels>) {}
    }

    pub fn start(_app: &AppHandle) {}

    pub fn update_path(_on: bool) {}
}

pub mod program {
    use std::process::ExitCode;

    /// `snapter-cli`. It fails with the same code as for any other problem on Windows.
    pub fn run() -> ExitCode {
        eprintln!("snapter-cli: AI agents can't get captures on macOS yet.");
        ExitCode::from(1)
    }
}
