//! What the app remembers, kept in a single `settings.json` in the data folder.
use std::cell::RefCell;
use std::path::PathBuf;
use parrot_core::files::Files;
use parrot_core::json::Json;

pub struct Settings { files: Files, items: RefCell<Vec<(String, Json)>> }

impl Settings {
    /// Starts empty if the file is missing or broken.
    pub fn open(files: &Files) -> Settings {
        let read = std::fs::read_to_string(Settings::path(files)).ok().and_then(|t| Json::parse(&t).ok());
        let items = match read { Some(Json::Obj(items)) => items, _ => Vec::new() };
        Settings { files: files.clone(), items: RefCell::new(items) }
    }

    fn path(files: &Files) -> PathBuf { files.data().join("settings.json") }

    pub fn get(&self, name: &str) -> Option<Json> { self.items.borrow().iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()) }

    /// Writes to disk only when the value changed. If the write fails, the app keeps running with the new value.
    pub fn set(&self, name: &str, value: Json) {
        if self.get(name).as_ref() == Some(&value) { return; }
        let mut items = self.items.borrow_mut();
        items.retain(|(k, _)| k != name);
        items.push((name.to_string(), value));
        let _ = self.files.write(&Settings::path(&self.files), format!("{}\n", Json::Obj(items.clone())).as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_and_survives_a_broken_file() {
        let files = Files::open().unwrap();
        let files = Files::sandbox(files.data().parent().unwrap(), "settings").unwrap();
        Settings::open(&files).set("window", vec![1.0, 2.0].into());
        Settings::open(&files).set("link", "x".into());
        let s = Settings::open(&files);
        assert_eq!((s.get("window"), s.get("link")), (Some(vec![1.0, 2.0].into()), Some("x".into())));
        files.write(&Settings::path(&files), b"{\"window\":").unwrap();
        assert_eq!(Settings::open(&files).get("window"), None);
    }
}
