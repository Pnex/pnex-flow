//! From Cargo

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
pub struct Graph<N: Clone, E: Clone> {
    nodes: BTreeMap<N, BTreeMap<N, E>>,
}

impl<N: Eq + Ord + Clone, E: Default + Clone> Graph<N, E> {
    pub fn new() -> Graph<N, E> {
        Graph { nodes: BTreeMap::new() }
    }

    pub fn add(&mut self, node: N) {
        self.nodes.entry(node).or_insert_with(BTreeMap::new);
    }

    pub fn link(&mut self, node: N, child: N) -> &mut E {
        self.nodes.entry(node).or_insert_with(BTreeMap::new).entry(child).or_insert_with(Default::default)
    }

    /// A topological sort of the `Graph`
    pub fn sort(&self) -> Vec<N> {
        let mut ret = Vec::new();
        let mut marks = BTreeSet::new();

        for node in self.nodes.keys() {
            self.sort_inner_visit(node, &mut ret, &mut marks);
        }

        ret
    }

    fn sort_inner_visit(&self, node: &N, dst: &mut Vec<N>, marks: &mut BTreeSet<N>) {
        if !marks.insert(node.clone()) {
            return;
        }

        for child in self.nodes[node].keys() {
            self.sort_inner_visit(child, dst, marks);
        }

        dst.push(node.clone());
    }
}
