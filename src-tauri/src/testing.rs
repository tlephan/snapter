//! For the unit tests: the app's state, with its data in a folder of its own.

use std::fs;
use std::ops::Deref;

use crate::config::ConfigStore;
use crate::paths::AppPaths;
use crate::AppState;

pub struct TestApp(AppState);

impl TestApp {
    /// `name` keeps tests that run at the same time apart.
    pub fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("snapter-app-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let paths = AppPaths::at(root).unwrap();
        let config = ConfigStore::load(paths.config.clone());
        Self(AppState::new(paths, config, true, Vec::new()))
    }
}

impl Deref for TestApp {
    type Target = AppState;

    fn deref(&self) -> &AppState {
        &self.0
    }
}

impl Drop for TestApp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0.paths.root);
    }
}
