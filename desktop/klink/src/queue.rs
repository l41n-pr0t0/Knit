//! The offline transfer queue (ADR-025): files, text and links shared with a paired device
//! that is away wait in `queue.json` in the config folder and go out, in order, when it
//! connects. Files are kept by path, not copied.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::share::Entry;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    File(PathBuf),
    /// A file and the folder it goes into, from a shared folder that did not get through whole.
    Inside(PathBuf, String),
    Text(String),
    Url(String),
}

impl What {
    pub fn kind(&self) -> &'static str {
        match self {
            What::File(_) | What::Inside(..) => "file",
            What::Text(_) => "text",
            What::Url(_) => "url",
        }
    }
    pub fn value(&self) -> String {
        match self {
            What::File(p) | What::Inside(p, _) => p.to_string_lossy().into_owned(),
            What::Text(s) | What::Url(s) => s.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub device: String,
    pub what: What,
}

pub struct Queue {
    path: PathBuf,
    items: Vec<Item>,
}

impl Queue {
    pub fn load(dir: &Path) -> Queue {
        let path = dir.join("queue.json");
        let items =
            std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Queue { path, items }
    }

    fn save(&self) -> io::Result<()> {
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&self.items).map_err(io::Error::other)?)?;
        std::fs::rename(tmp, &self.path)
    }

    /// Adds [what] at the end of [device]'s queue and returns its id.
    pub fn push(&mut self, device: &str, what: What) -> io::Result<u64> {
        let id = self.items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        self.items.push(Item { id, device: device.to_string(), what });
        if let Err(e) = self.save() {
            self.items.pop();
            return Err(e);
        }
        Ok(id)
    }

    pub fn remove(&mut self, id: u64) -> Option<Item> {
        let at = self.items.iter().position(|i| i.id == id)?;
        let item = self.items.remove(at);
        let _ = self.save();
        Some(item)
    }

    /// What a lost connection left over goes before everything that waits already.
    pub fn put_back(&mut self, device: &str, left: Vec<Entry>) -> io::Result<()> {
        self.items.retain(|i| !left.iter().any(|e| e.id == Some(i.id)));
        let next = self.items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        let left = left.into_iter().zip(next..).map(|(e, id)| Item { id, device: device.into(), what: e.what });
        self.items.splice(0..0, left);
        self.save()
    }

    /// Drops the files that wait for [device]; returns how many.
    pub fn clear_files(&mut self, device: &str) -> usize {
        let before = self.items.len();
        self.items.retain(|i| i.device != device || i.what.kind() != "file");
        let _ = self.save();
        before - self.items.len()
    }

    /// Empties [device]'s queue, or every queue; returns how many items went.
    pub fn clear(&mut self, device: Option<&str>) -> usize {
        let before = self.items.len();
        self.items.retain(|i| device.is_some_and(|d| i.device != d));
        let _ = self.save();
        before - self.items.len()
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// [device]'s items, oldest first.
    pub fn for_device(&self, device: &str) -> Vec<Item> {
        self.items.iter().filter(|i| i.device == device).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_in_order_per_device() {
        let dir = std::env::temp_dir().join(format!("kdc-queue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = std::fs::remove_file(dir.join("queue.json"));
        let mut q = Queue::load(&dir);
        let a1 = q.push("a", What::Text("one".into())).unwrap();
        q.push("b", What::Url("https://kde.org".into())).unwrap();
        let a2 = q.push("a", What::File("/tmp/x".into())).unwrap();
        q.push("a", What::Text("three".into())).unwrap();

        // A restart keeps everything, in the order it was queued.
        let mut q = Queue::load(&dir);
        let a: Vec<String> = q.for_device("a").iter().map(|i| i.what.value()).collect();
        assert_eq!(a, ["one", "/tmp/x", "three"]);
        assert_eq!(q.for_device("b").len(), 1);

        q.remove(a1);
        let mut q = Queue::load(&dir);
        assert_eq!(q.for_device("a")[0].id, a2);
        // A file that got stuck goes first, under an id of its own.
        let stuck = What::Inside("/tmp/x".into(), "Trip".into());
        q.put_back("a", vec![Entry { id: Some(a2), what: stuck.clone() }]).unwrap();
        let mut q = Queue::load(&dir);
        let a: Vec<What> = q.for_device("a").into_iter().map(|i| i.what).collect();
        assert_eq!(a, [stuck, What::Text("three".into())]);
        // Ids stay unique after removals.
        assert!(q.push("a", What::Text("four".into())).unwrap() > a2);
        assert_eq!(q.clear(Some("a")), 3);
        assert_eq!(Queue::load(&dir).items().len(), 1);
        assert_eq!(q.clear(None), 1);
        assert!(Queue::load(&dir).items().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
