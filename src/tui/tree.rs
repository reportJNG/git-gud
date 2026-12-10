//! The file tree of the selected repository.
//!
//! Responsibility: a flat, lazily expanded list of the files and folders under a root, with a
//! selection. Directories are read only when expanded, `.git` is never listed, and one folder shows
//! at most [`MAX_ENTRIES`] entries (the rest is summarised), so even `node_modules` costs nothing
//! until the user opens it. Pure apart from reading directories; unit-tested on temporary folders.
//!
//! Callers: `tui::app` (state and keys) and `tui::view` (drawing).

use std::fs;
use std::path::{Path, PathBuf};

/// Most entries listed for one folder.
pub const MAX_ENTRIES: usize = 1500;

/// One visible row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub depth: usize,
    pub expanded: bool,
    /// A row that only says "… N more" (not selectable as a file).
    pub filler: bool,
}

/// The visible rows and the selection.
#[derive(Debug, Clone, Default)]
pub struct FileTree {
    pub root: PathBuf,
    pub nodes: Vec<Node>,
    pub selected: usize,
}

/// The children of `dir`, folders first, then files, each sorted case-insensitively. Unreadable
/// folders give an empty list.
fn read_children(dir: &Path, depth: usize) -> Vec<Node> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut nodes: Vec<Node> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if name == ".git" {
                return None;
            }
            let path = e.path();
            let is_dir = path.is_dir();
            Some(Node {
                path,
                name,
                is_dir,
                depth,
                expanded: false,
                filler: false,
            })
        })
        .collect();
    nodes.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    if nodes.len() > MAX_ENTRIES {
        let more = nodes.len() - MAX_ENTRIES;
        nodes.truncate(MAX_ENTRIES);
        nodes.push(Node {
            path: dir.to_path_buf(),
            name: format!("… {more} more"),
            is_dir: false,
            depth,
            expanded: false,
            filler: true,
        });
    }
    nodes
}

impl FileTree {
    /// A tree showing the top level of `root`.
    pub fn new(root: &Path) -> FileTree {
        FileTree {
            root: root.to_path_buf(),
            nodes: read_children(root, 0),
            selected: 0,
        }
    }

    /// The selected row, if any.
    pub fn current(&self) -> Option<&Node> {
        self.nodes.get(self.selected)
    }

    /// Move the selection by `delta`, staying inside the list.
    pub fn move_by(&mut self, delta: isize) {
        if self.nodes.is_empty() {
            return;
        }
        let last = self.nodes.len() as isize - 1;
        self.selected = (self.selected as isize + delta).clamp(0, last) as usize;
    }

    /// Select the first or last row.
    pub fn jump(&mut self, to_end: bool) {
        self.selected = if to_end {
            self.nodes.len().saturating_sub(1)
        } else {
            0
        };
    }

    /// Expand the selected folder (reading it now) or collapse it. Returns `false` when the
    /// selection is not a folder.
    pub fn toggle(&mut self) -> bool {
        let Some(node) = self.nodes.get(self.selected).cloned() else {
            return false;
        };
        if !node.is_dir || node.filler {
            return false;
        }
        if node.expanded {
            self.collapse(self.selected);
        } else {
            let children = read_children(&node.path, node.depth + 1);
            self.nodes[self.selected].expanded = true;
            let at = self.selected + 1;
            self.nodes.splice(at..at, children);
        }
        true
    }

    /// Collapse the folder at `index`, dropping its visible descendants.
    fn collapse(&mut self, index: usize) {
        let depth = self.nodes[index].depth;
        let mut end = index + 1;
        while end < self.nodes.len() && self.nodes[end].depth > depth {
            end += 1;
        }
        self.nodes.drain(index + 1..end);
        self.nodes[index].expanded = false;
    }

    /// Left arrow: collapse an open folder, otherwise go to the parent row.
    pub fn collapse_or_parent(&mut self) {
        let Some(node) = self.nodes.get(self.selected) else {
            return;
        };
        if node.is_dir && node.expanded {
            self.collapse(self.selected);
            return;
        }
        let depth = node.depth;
        if depth == 0 {
            return;
        }
        if let Some(parent) = (0..self.selected)
            .rev()
            .find(|i| self.nodes[*i].depth < depth)
        {
            self.selected = parent;
        }
    }

    /// Rebuild the top level (after a repository switch or a refresh), keeping the selection index
    /// where possible and the expansion of top-level folders that were open.
    pub fn reload(&mut self) {
        let open: Vec<PathBuf> = self
            .nodes
            .iter()
            .filter(|n| n.expanded)
            .map(|n| n.path.clone())
            .collect();
        let keep = self.selected;
        *self = FileTree::new(&self.root.clone());
        for path in open {
            if let Some(i) = self.nodes.iter().position(|n| n.path == path) {
                self.selected = i;
                self.toggle();
            }
        }
        self.selected = keep.min(self.nodes.len().saturating_sub(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("src").join("inner")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("Alpha")).unwrap();
        fs::write(root.join("README.md"), "x").unwrap();
        fs::write(root.join("src").join("main.rs"), "x").unwrap();
        fs::write(root.join("src").join("inner").join("deep.rs"), "x").unwrap();
        tmp
    }

    fn names(tree: &FileTree) -> Vec<String> {
        tree.nodes
            .iter()
            .map(|n| format!("{}{}", "  ".repeat(n.depth), n.name))
            .collect()
    }

    #[test]
    fn folders_come_first_sorted_and_git_is_hidden() {
        let tmp = sample();
        let tree = FileTree::new(tmp.path());
        assert_eq!(names(&tree), ["Alpha", "src", "README.md"]);
    }

    #[test]
    fn expanding_and_collapsing_is_lazy_and_exact() {
        let tmp = sample();
        let mut tree = FileTree::new(tmp.path());
        tree.selected = 1; // src
        assert!(tree.toggle());
        assert_eq!(
            names(&tree),
            ["Alpha", "src", "  inner", "  main.rs", "README.md"]
        );
        tree.selected = 2; // inner
        assert!(tree.toggle());
        assert_eq!(
            names(&tree),
            [
                "Alpha",
                "src",
                "  inner",
                "    deep.rs",
                "  main.rs",
                "README.md"
            ]
        );
        tree.selected = 1;
        assert!(tree.toggle());
        assert_eq!(
            names(&tree),
            ["Alpha", "src", "README.md"],
            "collapsing drops all descendants"
        );
        tree.selected = 2;
        assert!(!tree.toggle(), "a file does not expand");
    }

    #[test]
    fn left_arrow_collapses_then_goes_to_the_parent() {
        let tmp = sample();
        let mut tree = FileTree::new(tmp.path());
        tree.selected = 1;
        tree.toggle();
        tree.selected = 3; // main.rs
        tree.collapse_or_parent();
        assert_eq!(tree.selected, 1);
        tree.collapse_or_parent();
        assert!(!tree.nodes[1].expanded);
    }

    #[test]
    fn selection_is_clamped() {
        let tmp = sample();
        let mut tree = FileTree::new(tmp.path());
        tree.move_by(-5);
        assert_eq!(tree.selected, 0);
        tree.move_by(99);
        assert_eq!(tree.selected, 2);
        tree.jump(false);
        assert_eq!(tree.selected, 0);
        let empty = tempfile::tempdir().unwrap();
        let mut none = FileTree::new(empty.path());
        none.move_by(1);
        none.jump(true);
        assert!(none.current().is_none());
        assert!(!none.toggle());
    }

    #[test]
    fn a_huge_folder_is_summarised() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..(MAX_ENTRIES + 7) {
            fs::write(tmp.path().join(format!("f{i:05}")), "").unwrap();
        }
        let tree = FileTree::new(tmp.path());
        assert_eq!(tree.nodes.len(), MAX_ENTRIES + 1);
        assert!(tree.nodes.last().unwrap().filler);
        assert_eq!(tree.nodes.last().unwrap().name, "… 7 more");
    }

    #[test]
    fn reload_keeps_open_folders_and_the_selection() {
        let tmp = sample();
        let mut tree = FileTree::new(tmp.path());
        tree.selected = 1;
        tree.toggle();
        tree.selected = 3;
        fs::write(tmp.path().join("src").join("new.rs"), "x").unwrap();
        tree.reload();
        assert!(names(&tree).contains(&"  new.rs".to_string()));
        assert_eq!(tree.selected, 3);
    }
}
