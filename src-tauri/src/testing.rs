//! For the unit tests: the app's state, with its data in a folder of its own, and what the page
//! expects to get from Rust.

use std::fs;
use std::ops::Deref;

use serde::Serialize;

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

/// Checks that the page gets the fields that `interface name` has in `types.ts`, and no others.
#[track_caller]
pub fn assert_page_knows(name: &str, value: &impl Serialize) {
    let value = serde_json::to_value(value).unwrap();
    let mut sent: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
    let mut known = fields_of(name);
    sent.sort();
    known.sort();
    assert_eq!(sent, known, "what is sent, and {name} in types.ts");
}

fn fields_of(interface: &str) -> Vec<String> {
    let (_, rest) = include_str!("../../src/types.ts")
        .split_once(&format!("export interface {interface} "))
        .unwrap_or_else(|| panic!("types.ts has no {interface}"));
    let (head, body) = rest.split_once('{').unwrap();
    let (body, _) = body.split_once("\n}").unwrap();
    let parent = head.trim().strip_prefix("extends ");
    let mut fields = parent.map(fields_of).unwrap_or_default();
    fields.extend(
        body.lines()
            .map(str::trim)
            .filter(|line| !line.starts_with(['/', '*']))
            .filter_map(|line| Some(line.split_once(':')?.0.to_owned())),
    );
    fields
}
