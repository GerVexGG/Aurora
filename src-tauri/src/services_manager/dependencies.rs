use super::{
    check,
    scm::{self, Handle, Row},
};
use crate::aurora_core::{contracts::Error, operations::Ticket};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Serialize)]
pub(crate) struct Node {
    name: String,
    display: Option<String>,
    state: Option<u32>,
    marker: Option<&'static str>,
    children: Vec<Node>,
}
pub(crate) type Graph = (Vec<Node>, Vec<Node>, bool);
struct Walk<'a> {
    manager: &'a Handle,
    rows: HashMap<String, &'a Row>,
    seen: HashSet<String>,
    stack: HashSet<String>,
    count: usize,
    partial: bool,
    reverse: bool,
    ticket: &'a Ticket,
}
fn marker(
    key: &str,
    stack: &HashSet<String>,
    seen: &HashSet<String>,
    depth: usize,
    count: usize,
) -> Option<&'static str> {
    if stack.contains(key) {
        Some("cycle")
    } else if seen.contains(key) {
        Some("repeat")
    } else if depth >= 6 || count >= 160 {
        Some("limit")
    } else {
        None
    }
}
impl Walk<'_> {
    fn visit(&mut self, name: String, depth: usize) -> Result<Node, Error> {
        check(self.ticket)?;
        let key = name.to_lowercase();
        let row = self.rows.get(&key).copied();
        let mut node = Node {
            name,
            display: row.map(|r| r.display.clone()),
            state: row.map(|r| r.state),
            marker: None,
            children: vec![],
        };
        let count = self.count;
        self.count += 1;
        if node.name.starts_with('+') {
            node.marker = Some("group");
            return Ok(node);
        }
        node.marker = marker(&key, &self.stack, &self.seen, depth, count);
        match node.marker {
            Some("limit") => self.partial = true,
            Some(_) => {}
            None => {
                self.seen.insert(key.clone());
                self.stack.insert(key.clone());
                let related = if self.reverse {
                    scm::dependents(self.manager, &node.name).ok()
                } else {
                    row.and_then(|r| scm::config(self.manager, &mut r.clone(), false).ok())
                        .map(|c| c.dependencies)
                };
                if let Some(related) = related {
                    for name in related.into_iter().take(161) {
                        if self.count >= 160 {
                            self.partial = true;
                            break;
                        }
                        node.children.push(self.visit(name, depth + 1)?);
                    }
                } else {
                    node.marker = Some("unknown");
                    self.partial = true;
                }
                self.stack.remove(&key);
            }
        }
        Ok(node)
    }
}
pub(super) fn build(rows: &[Row], row: &Row, ticket: &Ticket) -> Result<Graph, Error> {
    let manager = scm::manager(false)?;
    let mut walker = Walk {
        manager: &manager,
        rows: rows.iter().map(|r| (r.name.to_lowercase(), r)).collect(),
        seen: HashSet::new(),
        stack: HashSet::new(),
        count: 0,
        partial: false,
        reverse: false,
        ticket,
    };
    let direct = walker.visit(row.name.clone(), 0)?;
    let forward = if direct.marker == Some("unknown") {
        vec![direct]
    } else {
        direct.children
    };
    walker.seen.clear();
    walker.count = 0;
    walker.reverse = true;
    let dependent = walker.visit(row.name.clone(), 0)?;
    let reverse = if dependent.marker == Some("unknown") {
        vec![dependent]
    } else {
        dependent.children
    };
    Ok((forward, reverse, walker.partial))
}
#[test]
fn depth_repeat_and_cycles_are_bounded() {
    let mut stack = HashSet::from(["a".into()]);
    let seen = stack.clone();
    assert_eq!(marker("a", &stack, &seen, 0, 2), Some("cycle"));
    stack.clear();
    assert_eq!(marker("a", &stack, &seen, 0, 2), Some("repeat"));
    assert_eq!(marker("b", &stack, &seen, 6, 2), Some("limit"));
    assert_eq!(marker("b", &stack, &seen, 2, 160), Some("limit"));
}
