// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

//! Lets a test write a recording without touching `tests/fixtures`.

use super::recording::Target;
use serde_json::Value;
use std::path::PathBuf;

/// A place for one test's fixture, removed when the test ends. The fixture is named for today,
/// because a recording may only hold times near the day in its name.
pub struct Folder(pub PathBuf, String);

impl Folder {
    pub fn new(test: &str, run: &str) -> Self {
        let path = std::env::temp_dir().join(format!("binance-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let today = jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::UTC);
        Self(path, format!("{run}-{}.json", today.date()))
    }

    pub fn target(&self) -> Target {
        Target::new(self.file()).unwrap()
    }

    pub fn file(&self) -> PathBuf {
        self.0.join(&self.1)
    }

    /// What was written.
    pub fn text(&self) -> String {
        std::fs::read_to_string(self.file()).unwrap()
    }

    /// What was written, read back.
    pub fn written(&self) -> Value {
        serde_json::from_str(&self.text()).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
