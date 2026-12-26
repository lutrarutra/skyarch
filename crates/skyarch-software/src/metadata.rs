//! An app's signed metadata, as Flatpak has read it: which runtime it needs, and what it may reach.
//!
//! It is a key file, and GLib's own reader has the last word on what one says, as Flatpak acts on
//! that. A second reader would differ somewhere, and an app could write its file so that the card
//! says less than what it gets. So `skyarch-flatpak` sends every value as GLib read it, and nothing
//! here reads the file.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A key's value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Value {
    /// Read as one text.
    pub text: String,
    /// Read as a list.
    pub list: Vec<String>,
}

/// Every group of the file, with its keys and their values.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Metadata(BTreeMap<String, BTreeMap<String, Value>>);

impl Metadata {
    /// Adds what the key `key` of `group` says.
    pub fn insert(&mut self, group: &str, key: &str, value: Value) {
        self.0
            .entry(group.to_owned())
            .or_default()
            .insert(key.to_owned(), value);
    }

    /// Made up from groups, keys and values, whose items are parted by `;`: for tests.
    pub fn of(all: &[(&str, &str, &str)]) -> Metadata {
        let mut metadata = Metadata::default();
        for (group, key, text) in all {
            let items = text.split(';').filter(|item| !item.is_empty());
            let value = Value {
                text: (*text).to_owned(),
                list: items.map(str::to_owned).collect(),
            };
            metadata.insert(group, key, value);
        }
        metadata
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The groups with their keys, in the order of their names.
    pub fn groups(&self) -> impl Iterator<Item = (&str, impl Iterator<Item = &str>)> {
        let groups = self.0.iter();
        groups.map(|(group, keys)| (group.as_str(), keys.keys().map(String::as_str)))
    }

    /// The keys of `group` with their values, in the order of their names.
    pub fn group(&self, group: &str) -> impl Iterator<Item = (&str, &Value)> {
        let keys = self.0.get(group).into_iter().flatten();
        keys.map(|(key, value)| (key.as_str(), value))
    }

    /// The value of `key` in `group`, as one text.
    pub fn text(&self, group: &str, key: &str) -> Option<&str> {
        Some(self.0.get(group)?.get(key)?.text.as_str())
    }

    /// The value of `key` in `group`, as a list; empty where there is none.
    pub fn list(&self, group: &str, key: &str) -> &[String] {
        let value = self.0.get(group).and_then(|keys| keys.get(key));
        value.map_or(&[], |value| value.list.as_slice())
    }
}
