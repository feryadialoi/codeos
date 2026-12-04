//! Undo history as a tree, as vim keeps it: undoing and then editing starts a new branch and
//! keeps the old one. Each node is a state of the text (a rope, which shares its pieces with
//! the others, so a state is cheap). `g-` and `g+` walk the states in the order they were
//! made, whatever branch they are on. The tree can be saved and read back (persistent undo)
//! as the edits between states.

use ropey::Rope;
use serde_json::{Value, json};

/// One state of the text.
#[derive(Clone)]
pub struct Node {
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// The branch redo goes down: the child last left or made.
    last_child: Option<usize>,
    /// The text, except for the current node, whose text is the file's live text (it is
    /// copied here when the current node is left).
    pub(crate) text: Rope,
    pub cursor: usize,
    pub anchor: Option<usize>,
    pub revision: u64,
    /// Seconds since the Unix epoch when the state was made.
    pub time: u64,
    /// Order of making: g- and g+ step through it.
    pub seq: usize,
    /// Dropped by `collapse` (folded into one step); never shown or saved.
    dead: bool,
    /// The edit from the parent's text to this one, once worked out.
    edit: Option<Edit>,
}

/// What changed between two texts: at a character, what was taken out and what put in.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub at: usize,
    pub removed: String,
    pub inserted: String,
}

impl Edit {
    /// The smallest edit from `a` to `b`: the part between their common start and end.
    pub fn between(a: &Rope, b: &Rope) -> Edit {
        let prefix = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
        let (la, lb) = (a.len_chars(), b.len_chars());
        let room = la.min(lb) - prefix;
        let suffix = a.chars_at(la).reversed().zip(b.chars_at(lb).reversed()).take(room).take_while(|(x, y)| x == y).count();
        Edit { at: prefix, removed: a.slice(prefix..la - suffix).to_string(), inserted: b.slice(prefix..lb - suffix).to_string() }
    }

    fn apply(&self, text: &Rope) -> Rope {
        let mut t = text.clone();
        t.remove(self.at..self.at + self.removed.chars().count());
        t.insert(self.at, &self.inserted);
        t
    }

    fn undo(&self, text: &Rope) -> Rope {
        let mut t = text.clone();
        t.remove(self.at..self.at + self.inserted.chars().count());
        t.insert(self.at, &self.removed);
        t
    }

    /// A short line saying what the edit did: `+ "word"`, `- "line⏎"`, `"old" → "new"`.
    pub fn summary(&self) -> String {
        let short = |s: &str| {
            let flat: String = s.chars().map(|c| if c == '\n' { '⏎' } else if c == '\t' { ' ' } else { c }).collect();
            let flat = flat.trim().to_string();
            if flat.chars().count() > 24 { format!("\"{}…\"", flat.chars().take(23).collect::<String>()) } else { format!("\"{flat}\"") }
        };
        match (self.removed.is_empty(), self.inserted.is_empty()) {
            (true, true) => "no change".into(),
            (true, false) => format!("+ {}", short(&self.inserted)),
            (false, true) => format!("- {}", short(&self.removed)),
            (false, false) => format!("{} → {}", short(&self.removed), short(&self.inserted)),
        }
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub struct Tree {
    pub nodes: Vec<Node>,
    pub current: usize,
    next_seq: usize,
}

impl Tree {
    pub fn new(text: Rope, revision: u64) -> Tree {
        let root = Node {
            parent: None,
            children: Vec::new(),
            last_child: None,
            text,
            cursor: 0,
            anchor: None,
            revision,
            time: now(),
            seq: 0,
            dead: false,
            edit: None,
        };
        Tree { nodes: vec![root], current: 0, next_seq: 1 }
    }

    /// Copies the live text and cursor into the current node, before it is left.
    fn freeze(&mut self, live: &Rope, cursor: usize, anchor: Option<usize>, revision: u64) {
        let n = &mut self.nodes[self.current];
        n.text = live.clone();
        n.cursor = cursor;
        n.anchor = anchor;
        n.revision = revision;
    }

    /// Before an edit: the state now is kept, and the edit makes a new child of it.
    pub fn checkpoint(&mut self, live: &Rope, cursor: usize, anchor: Option<usize>, revision: u64) {
        self.freeze(live, cursor, anchor, revision);
        let parent = self.current;
        let node = Node {
            parent: Some(parent),
            children: Vec::new(),
            last_child: None,
            text: live.clone(),
            cursor,
            anchor,
            revision,
            time: now(),
            seq: self.next_seq,
            dead: false,
            edit: None,
        };
        self.next_seq += 1;
        self.nodes.push(node);
        let id = self.nodes.len() - 1;
        self.nodes[parent].children.push(id);
        self.nodes[parent].last_child = Some(id);
        self.current = id;
    }

    /// How many undo steps lead back to the first state.
    pub fn depth(&self) -> usize {
        let mut d = 0;
        let mut n = self.current;
        while let Some(p) = self.nodes[n].parent {
            d += 1;
            n = p;
        }
        d
    }

    /// Folds the steps made after `depth` into one: the current state's parent becomes the
    /// state that was `depth` steps from the first.
    pub fn collapse(&mut self, depth: usize) {
        let mut path = vec![self.current];
        while let Some(p) = self.nodes[*path.last().unwrap()].parent {
            path.push(p);
        }
        path.reverse();
        // path[i] is the state i steps from the first; the current state is the last.
        if path.len() <= depth + 2 {
            return;
        }
        let (keep, first_dropped) = (path[depth], path[depth + 1]);
        self.nodes[keep].children.retain(|&c| c != first_dropped);
        let mut stack = vec![first_dropped];
        while let Some(n) = stack.pop() {
            if n == self.current {
                continue;
            }
            self.nodes[n].dead = true;
            stack.extend(self.nodes[n].children.iter().copied());
        }
        let cur = self.current;
        self.nodes[cur].parent = Some(keep);
        self.nodes[cur].edit = None;
        self.nodes[keep].children.push(cur);
        self.nodes[keep].last_child = Some(cur);
    }

    /// Goes to another state: returns it, with its text, cursor and revision to restore.
    pub fn go(&mut self, to: usize, live: &Rope, cursor: usize, anchor: Option<usize>, revision: u64) -> Option<&Node> {
        if to == self.current || self.nodes.get(to).is_none_or(|n| n.dead) {
            return None;
        }
        self.freeze(live, cursor, anchor, revision);
        // Redo from any state on the way leads back here.
        let mut n = to;
        while let Some(p) = self.nodes[n].parent {
            self.nodes[p].last_child = Some(n);
            n = p;
        }
        self.current = to;
        Some(&self.nodes[to])
    }

    pub fn undo_target(&self) -> Option<usize> {
        self.nodes[self.current].parent
    }

    pub fn redo_target(&self) -> Option<usize> {
        let n = &self.nodes[self.current];
        n.last_child.or_else(|| n.children.last().copied())
    }

    /// g- and g+: the state made just before or after the current one, `n` times.
    pub fn time_target(&self, newer: bool, n: usize) -> Option<usize> {
        let mut order: Vec<usize> = (0..self.nodes.len()).filter(|&i| !self.nodes[i].dead).collect();
        order.sort_by_key(|&i| self.nodes[i].seq);
        let at = order.iter().position(|&i| i == self.current)?;
        let to = if newer { (at + n).min(order.len() - 1) } else { at.saturating_sub(n) };
        (to != at).then(|| order[to])
    }

    /// The text of a state; the current one's is `live`.
    pub fn text_of<'a>(&'a self, id: usize, live: &'a Rope) -> &'a Rope {
        if id == self.current { live } else { &self.nodes[id].text }
    }

    /// What a state changed from its parent, worked out once for states left behind.
    pub fn edit_of(&mut self, id: usize, live: &Rope) -> Option<Edit> {
        let parent = self.nodes[id].parent?;
        if id != self.current
            && let Some(e) = &self.nodes[id].edit
        {
            return Some(e.clone());
        }
        let e = Edit::between(self.text_of(parent, live), self.text_of(id, live));
        if id != self.current && parent != self.current {
            self.nodes[id].edit = Some(e.clone());
        }
        Some(e)
    }

    /// The states in tree order for the Undo Tree panel: each with how deep its branch is
    /// nested. A state's newest child continues its line; older children are branches
    /// drawn first, one step in.
    pub fn outline(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut stack = vec![(0usize, 0usize)];
        while let Some((id, depth)) = stack.pop() {
            out.push((id, depth));
            let mut kids: Vec<usize> = self.nodes[id].children.iter().copied().filter(|&c| !self.nodes[c].dead).collect();
            kids.sort_by_key(|&c| self.nodes[c].seq);
            // Popped last-in first: the main line goes on the stack first, the branches after.
            if let Some(&main) = kids.last() {
                stack.push((main, depth));
            }
            for &k in kids[..kids.len().saturating_sub(1)].iter().rev() {
                stack.push((k, depth + 1));
            }
        }
        out
    }

    /// The tree as JSON for persistent undo: each live state's edit from its parent (worked
    /// out here and kept), and a hash of the current text, which must match the file when it
    /// is read back.
    pub fn save_json(&mut self, live: &Rope) -> Value {
        let ids: Vec<usize> = (0..self.nodes.len()).filter(|&i| !self.nodes[i].dead).collect();
        let index = |id: usize| ids.iter().position(|&i| i == id);
        let mut nodes = Vec::new();
        for &id in &ids {
            let edit = self.edit_of(id, live);
            let n = &self.nodes[id];
            nodes.push(json!({
                "parent": n.parent.and_then(index),
                "last": n.last_child.and_then(index),
                "seq": n.seq,
                "time": n.time,
                "cursor": n.cursor,
                "at": edit.as_ref().map(|e| e.at),
                "removed": edit.as_ref().map(|e| e.removed.clone()),
                "inserted": edit.as_ref().map(|e| e.inserted.clone()),
            }));
        }
        json!({ "version": 1, "hash": hash(live), "current": index(self.current), "nodes": nodes })
    }

    /// Reads a tree saved by `save_json`, if it was saved for `live` (the file's text now).
    /// `revisions` hands out a revision for each state.
    pub fn from_json(v: &Value, live: &Rope, mut revisions: impl FnMut() -> u64) -> Option<Tree> {
        if v["version"].as_u64() != Some(1) || v["hash"].as_str() != Some(&hash(live)) {
            return None;
        }
        let saved = v["nodes"].as_array()?;
        let current = v["current"].as_u64()? as usize;
        let mut nodes: Vec<Node> = Vec::with_capacity(saved.len());
        let mut edits: Vec<Option<Edit>> = Vec::with_capacity(saved.len());
        for (i, s) in saved.iter().enumerate() {
            let parent = s["parent"].as_u64().map(|p| p as usize);
            // Parents come first, as the tree is built.
            if parent.is_some_and(|p| p >= i) || (parent.is_none() && i != 0) {
                return None;
            }
            let edit = match parent {
                Some(_) => Some(Edit {
                    at: s["at"].as_u64()? as usize,
                    removed: s["removed"].as_str()?.to_string(),
                    inserted: s["inserted"].as_str()?.to_string(),
                }),
                None => None,
            };
            nodes.push(Node {
                parent,
                children: Vec::new(),
                last_child: s["last"].as_u64().map(|l| l as usize),
                text: Rope::new(),
                cursor: s["cursor"].as_u64().unwrap_or(0) as usize,
                anchor: None,
                revision: 0,
                time: s["time"].as_u64().unwrap_or(0),
                seq: s["seq"].as_u64().unwrap_or(i as u64) as usize,
                dead: false,
                edit: edit.clone(),
            });
            edits.push(edit);
            if let Some(p) = parent {
                nodes[p].children.push(i);
            }
        }
        if current >= nodes.len() {
            return None;
        }
        // The first text: the live one with the current branch's edits undone.
        let mut text = live.clone();
        let mut n = current;
        while let Some(p) = nodes[n].parent {
            let e = edits[n].as_ref()?;
            if e.at + e.inserted.chars().count() > text.len_chars() || text.slice(e.at..e.at + e.inserted.chars().count()) != e.inserted.as_str() {
                return None;
            }
            text = e.undo(&text);
            n = p;
        }
        nodes[0].text = text;
        for i in 1..nodes.len() {
            let p = nodes[i].parent?;
            let e = edits[i].as_ref()?;
            let base = &nodes[p].text;
            if e.at + e.removed.chars().count() > base.len_chars() {
                return None;
            }
            nodes[i].text = e.apply(base);
        }
        if nodes[current].text != *live {
            return None;
        }
        for n in nodes.iter_mut() {
            n.revision = revisions();
        }
        let next_seq = nodes.iter().map(|n| n.seq).max().unwrap_or(0) + 1;
        Some(Tree { nodes, current, next_seq })
    }
}

/// A stable hash of a text (FNV-1a over its bytes), to know a saved history is for it.
pub fn hash(text: &Rope) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for chunk in text.chunks() {
        for b in chunk.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    format!("{h:016x}-{}", text.len_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies an edit through the tree the way File does: checkpoint, then change.
    fn edit(t: &mut Tree, live: &mut Rope, at: usize, remove: usize, insert: &str) {
        t.checkpoint(live, at, None, 0);
        live.remove(at..at + remove);
        live.insert(at, insert);
    }

    fn go(t: &mut Tree, live: &mut Rope, to: impl Fn(&Tree) -> Option<usize>) {
        let to = to(t).unwrap();
        let text = t.go(to, live, 0, None, 0).unwrap().text.clone();
        *live = text;
    }

    #[test]
    fn a_new_edit_after_undo_keeps_the_old_branch_and_time_walks_both() {
        let mut live = Rope::from_str("one");
        let mut t = Tree::new(live.clone(), 0);
        edit(&mut t, &mut live, 3, 0, " two");
        edit(&mut t, &mut live, 7, 0, " three");
        go(&mut t, &mut live, |t| t.undo_target());
        assert_eq!(live, "one two");
        edit(&mut t, &mut live, 7, 0, " four");
        assert_eq!(t.outline().iter().map(|o| o.1).collect::<Vec<_>>(), [0, 0, 1, 0]);
        // g- goes to the state made before this one: the old branch's "three".
        go(&mut t, &mut live, |t| t.time_target(false, 1));
        assert_eq!(live, "one two three");
        go(&mut t, &mut live, |t| t.time_target(false, 2));
        assert_eq!(live, "one");
        go(&mut t, &mut live, |t| t.time_target(true, 3));
        assert_eq!(live, "one two four");
        // Redo follows the branch last visited.
        go(&mut t, &mut live, |t| t.undo_target());
        go(&mut t, &mut live, |t| t.redo_target());
        assert_eq!(live, "one two four");
        assert_eq!(t.edit_of(t.current, &live).unwrap().summary(), "+ \"four\"");
    }

    #[test]
    fn saved_history_reads_back_only_for_the_same_text() {
        let mut live = Rope::from_str("a\nb\n");
        let mut t = Tree::new(live.clone(), 0);
        edit(&mut t, &mut live, 2, 1, "B");
        edit(&mut t, &mut live, 0, 0, "x");
        go(&mut t, &mut live, |t| t.undo_target());
        edit(&mut t, &mut live, 4, 0, "c\n");
        let saved = t.save_json(&live);
        let text = serde_json::to_string(&saved).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        let mut n = 0;
        let mut back = Tree::from_json(&v, &live, || {
            n += 1;
            n
        })
        .unwrap();
        assert_eq!(back.nodes.len(), 4);
        go(&mut back, &mut live, |t| t.time_target(false, 1));
        assert_eq!(live, "xa\nB\n");
        go(&mut back, &mut live, |t| t.time_target(false, 5));
        assert_eq!(live, "a\nb\n");
        assert!(Tree::from_json(&v, &Rope::from_str("other"), || 0).is_none());
    }

    #[test]
    fn collapse_folds_steps_into_one() {
        let mut live = Rope::from_str("");
        let mut t = Tree::new(live.clone(), 0);
        edit(&mut t, &mut live, 0, 0, "a");
        let depth = t.depth();
        edit(&mut t, &mut live, 1, 0, "b");
        edit(&mut t, &mut live, 2, 0, "c");
        t.collapse(depth);
        go(&mut t, &mut live, |t| t.undo_target());
        assert_eq!(live, "a");
        assert_eq!(t.time_target(true, 1).map(|i| t.nodes[i].seq), Some(3));
    }
}
