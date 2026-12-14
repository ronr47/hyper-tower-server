use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Clone, Debug)]
pub struct Node {
    pub id: usize,
    pub name: String,
    pub deps: Vec<String>,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub cmd: String,
}

pub struct BuildGraph {
    pub nodes: Vec<Node>,
    pub name_to_id: HashMap<String, usize>,
}

impl BuildGraph {
    pub fn parse(src: &str) -> Result<Self, String> {
        let mut nodes = Vec::new();
        let mut name_to_id = HashMap::new();
        let mut current: Option<Node> = None;

        for (line_no, raw_line) in src.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("node ") {
                if let Some(n) = current.take() {
                    Self::push_node(&mut nodes, &mut name_to_id, n)?;
                }
                let name = rest.trim().to_string();
                if name.is_empty() {
                    return Err(format!("line {}: empty node name", line_no + 1));
                }
                current = Some(Node {
                    id: nodes.len(),
                    name,
                    deps: Vec::new(),
                    inputs: Vec::new(),
                    outputs: Vec::new(),
                    cmd: String::new(),
                });
            } else if let Some(n) = current.as_mut() {
                if let Some(v) = line.strip_prefix("deps:") {
                    n.deps = v.split_whitespace().map(String::from).collect();
                } else if let Some(v) = line.strip_prefix("in:") {
                    n.inputs = v.split_whitespace().map(String::from).collect();
                } else if let Some(v) = line.strip_prefix("out:") {
                    n.outputs = v.split_whitespace().map(String::from).collect();
                } else if let Some(v) = line.strip_prefix("cmd:") {
                    n.cmd = v.trim().to_string();
                } else {
                    return Err(format!(
                        "line {}: unknown directive '{}'",
                        line_no + 1,
                        line
                    ));
                }
            } else {
                return Err(format!(
                    "line {}: directive outside node block",
                    line_no + 1
                ));
            }
        }

        if let Some(n) = current.take() {
            Self::push_node(&mut nodes, &mut name_to_id, n)?;
        }

        if nodes.is_empty() {
            return Err("Hyperfile contains zero nodes".into());
        }

        let graph = Self { nodes, name_to_id };
        graph.validate()?;
        Ok(graph)
    }

    fn push_node(
        nodes: &mut Vec<Node>,
        map: &mut HashMap<String, usize>,
        mut node: Node,
    ) -> Result<(), String> {
        if node.cmd.is_empty() {
            return Err(format!("node '{}' missing 'cmd:'", node.name));
        }
        if map.contains_key(&node.name) {
            return Err(format!("duplicate node '{}'", node.name));
        }
        node.id = nodes.len();
        map.insert(node.name.clone(), node.id);
        nodes.push(node);
        Ok(())
    }

    fn validate(&self) -> Result<(), String> {
        let n = self.nodes.len();
        let mut indegree = vec![0usize; n];
        let mut adj = vec![Vec::new(); n];
        for node in &self.nodes {
            for dep in &node.deps {
                let &dep_id = self
                    .name_to_id
                    .get(dep)
                    .ok_or_else(|| format!("node '{}' depends on unknown '{}'", node.name, dep))?;
                adj[dep_id].push(node.id);
                indegree[node.id] += 1;
            }
        }
        let mut q: VecDeque<usize> = indegree
            .iter()
            .enumerate()
            .filter_map(|(i, &d)| if d == 0 { Some(i) } else { None })
            .collect();
        let mut visited = 0;
        while let Some(u) = q.pop_front() {
            visited += 1;
            for &v in &adj[u] {
                indegree[v] -= 1;
                if indegree[v] == 0 {
                    q.push_back(v);
                }
            }
        }
        if visited != n {
            return Err("cycle detected in build dependency graph".into());
        }
        Ok(())
    }

    pub fn causal_cone(&self, target: Option<&str>) -> Result<HashSet<usize>, String> {
        let mut active = HashSet::new();
        let mut stack = Vec::new();
        match target {
            Some(t) => {
                let &id = self
                    .name_to_id
                    .get(t)
                    .ok_or_else(|| format!("unknown target '{}'", t))?;
                stack.push(id);
            }
            None => {
                for n in &self.nodes {
                    stack.push(n.id);
                }
            }
        }
        while let Some(id) = stack.pop() {
            if active.insert(id) {
                for dep in &self.nodes[id].deps {
                    stack.push(self.name_to_id[dep]);
                }
            }
        }
        Ok(active)
    }
}
