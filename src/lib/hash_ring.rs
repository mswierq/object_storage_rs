use std::collections::HashSet;
use uuid::Uuid;
use xxhash_rust::xxh3::xxh3_64;

pub type ObjectID = String;
pub type NodeID = String;
pub type Token = u64;

const HASH_RING_VNODES_PER_NODE: u64 = 256;

pub fn new_object_id() -> ObjectID {
    Uuid::new_v4().to_string()
}

fn hash(data: impl AsRef<[u8]>) -> Token {
    xxh3_64(data.as_ref())
}

struct Node {
    id: NodeID,
}

impl Node {
    fn new(id: &str) -> Node {
        Node { id: id.to_string() }
    }
}

struct VNode {
    token: Token,
    node_id: NodeID,
}

impl VNode {
    fn new(token: Token, node_id: NodeID) -> VNode {
        VNode { token, node_id }
    }
}
struct HashRing {
    vnodes: Vec<VNode>,
}

impl HashRing {
    pub fn new(nodes: &[Node]) -> Result<HashRing, String> {
        if nodes.is_empty() {
            return Err("No nodes provided".to_string());
        }
        if nodes.iter().map(|n| &n.id).collect::<HashSet<_>>().len() != nodes.len() {
            return Err("Duplicate nodes provided".to_string());
        }
        let vnodes = HashRing::build_vnodes(nodes, HASH_RING_VNODES_PER_NODE);
        Ok(HashRing { vnodes })
    }

    fn build_vnodes(nodes: &[Node], vnodes_per_node: u64) -> Vec<VNode> {
        let mut vnodes = Vec::new();

        for node in nodes {
            for i in 0..vnodes_per_node {
                let mut input = Vec::new();
                input.reserve(node.id.len() + size_of::<u64>());
                input.extend_from_slice(node.id.as_bytes());
                input.extend_from_slice(&i.to_le_bytes());

                let token = hash(&input);

                vnodes.push(VNode {
                    token,
                    node_id: node.id.clone(),
                });
            }
        }

        vnodes.sort_by_key(|v| v.token);
        vnodes
    }

    pub fn get_node(&self, object_id: &ObjectID) -> NodeID {
        let token = hash(object_id);
        self.find_vnode(token).node_id.clone()
    }

    fn find_vnode(&self, token: Token) -> &VNode {
        match self.vnodes.binary_search_by_key(&token, |v| v.token) {
            Ok(i) => &self.vnodes[i], // exact match
            Err(i) => {
                // insert match maintaining sorted order
                if i == self.vnodes.len() {
                    &self.vnodes[0] // wrap around
                } else {
                    &self.vnodes[i]
                }
            }
        }
    }
}

#[derive(PartialEq, Debug)]
struct MoveRange {
    token: Token,
    dst_node_id: NodeID,
}

fn diff_rings(old_ring: &HashRing, new_ring: &HashRing, src_node_id: NodeID) -> Vec<MoveRange> {
    let mut moves = Vec::new();
    for new_vnode in &new_ring.vnodes {
        let old_vnode = old_ring.find_vnode(new_vnode.token);
        if old_vnode.node_id != new_vnode.node_id && src_node_id == old_vnode.node_id {
            moves.push(MoveRange {
                token: new_vnode.token,
                dst_node_id: new_vnode.node_id.clone(),
            });
        }
    }
    moves
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn test_hash_ring_objects_distribution() {
        let nodes = vec![
            Node::new("A"),
            Node::new("B"),
            Node::new("C"),
            Node::new("D"),
            Node::new("E"),
        ];
        let ring = HashRing::new(&nodes).unwrap();

        let mut object_counts = HashMap::new();

        const N_OBJECTS: usize = 1_000_000;

        for i in 0..N_OBJECTS {
            let object_id = format!("object_{}", i);
            let node_id = ring.get_node(&object_id);
            assert!(nodes.iter().any(|n| n.id == node_id));
            object_counts
                .entry(node_id)
                .and_modify(|count| *count += 1)
                .or_insert(1);
        }

        for node_id in object_counts.keys() {
            let count = object_counts[node_id];
            assert!(
                count < (N_OBJECTS as f32 / nodes.len() as f32 * 1.05) as usize
                    && count > (N_OBJECTS as f32 / nodes.len() as f32 * 0.95) as usize,
                "Node {}: expected objects count {} deviates more than 5% from the baseline value {}",
                node_id,
                count,
                N_OBJECTS / nodes.len()
            );
        }
    }

    #[test]
    fn test_hash_ring_nodes_distribution() {
        let nodes = vec![
            Node::new("A"),
            Node::new("B"),
            Node::new("C"),
            Node::new("D"),
            Node::new("E"),
        ];
        let ring = HashRing::new(&nodes).unwrap();

        let mut vnode_counts = HashMap::new();

        for vnode in &ring.vnodes {
            vnode_counts
                .entry(vnode.node_id.clone())
                .and_modify(|count| *count += 1)
                .or_insert(1);
        }

        for node_id in vnode_counts.keys() {
            let count = vnode_counts[node_id];
            assert!(
                count < (HASH_RING_VNODES_PER_NODE as f32 * 1.05) as usize
                    && count > (HASH_RING_VNODES_PER_NODE as f32 * 0.95) as usize,
                "Node {}: expected vnodes count {} deviates more than 5% from the baseline value {}",
                node_id,
                count,
                HASH_RING_VNODES_PER_NODE
            );
        }
    }

    #[test]
    fn test_hash_ring_find_node() {
        let ring = HashRing {
            vnodes: vec![
                VNode::new(10, "A".to_string()),
                VNode::new(30, "B".to_string()),
                VNode::new(50, "C".to_string()),
            ],
        };

        assert_eq!(ring.find_vnode(20).node_id, "B");
        assert_eq!(ring.find_vnode(5).node_id, "A");
        assert_eq!(ring.find_vnode(10).node_id, "A"); // exact match
        assert_eq!(ring.find_vnode(51).node_id, "A"); // wrap around
    }

    #[test]
    fn test_hash_ring_stability() {
        let nodes = vec![
            Node::new("A"),
            Node::new("B"),
            Node::new("C"),
            Node::new("D"),
            Node::new("E"),
        ];
        let ring = HashRing::new(&nodes).unwrap();

        let key = hash("test-object");

        assert_eq!(ring.find_vnode(key).node_id, ring.find_vnode(key).node_id);
    }

    #[test]
    fn test_hash_ring_empty_nodes() {
        let nodes = vec![];
        assert!(HashRing::new(&nodes).is_err());
    }

    #[test]
    fn test_hash_ring_duplicated_nodes() {
        let nodes = vec![Node::new("A"), Node::new("A")];
        assert!(HashRing::new(&nodes).is_err());
    }

    #[test]
    fn test_hash_ring_move_range() {
        let old_ring = HashRing {
            vnodes: vec![
                VNode::new(10, "A".to_string()),
                VNode::new(30, "B".to_string()),
                VNode::new(50, "C".to_string()),
                VNode::new(70, "A".to_string()),
                VNode::new(90, "B".to_string()),
                VNode::new(110, "C".to_string()),
            ],
        };
        let new_ring = HashRing {
            vnodes: vec![
                VNode::new(10, "A".to_string()),
                VNode::new(20, "D".to_string()),
                VNode::new(30, "B".to_string()),
                VNode::new(50, "C".to_string()),
                VNode::new(60, "D".to_string()),
                VNode::new(70, "A".to_string()),
                VNode::new(90, "B".to_string()),
                VNode::new(100, "D".to_string()),
                VNode::new(110, "C".to_string()),
            ],
        };
        let a_moves = diff_rings(&old_ring, &new_ring, "A".to_string());
        let b_moves = diff_rings(&old_ring, &new_ring, "B".to_string());
        let c_moves = diff_rings(&old_ring, &new_ring, "C".to_string());

        assert_eq!(a_moves.len(), 1);
        assert_eq!(b_moves.len(), 1);
        assert_eq!(c_moves.len(), 1);

        assert_eq!(
            a_moves[0],
            MoveRange {
                token: 60,
                dst_node_id: "D".to_string()
            }
        );
        assert_eq!(
            b_moves[0],
            MoveRange {
                token: 20,
                dst_node_id: "D".to_string()
            }
        );
        assert_eq!(
            c_moves[0],
            MoveRange {
                token: 100,
                dst_node_id: "D".to_string()
            }
        );
    }

    #[test]
    fn test_hash_ring_move_range_distribution() {
        let nodes = vec![Node::new("A"), Node::new("B"), Node::new("C")];
        let old_ring = HashRing::new(&nodes).unwrap();
        let nodes = vec![
            Node::new("A"),
            Node::new("B"),
            Node::new("C"),
            Node::new("D"),
        ];
        let new_ring = HashRing::new(&nodes).unwrap();

        let a_moves = diff_rings(&old_ring, &new_ring, "A".to_string());
        let b_moves = diff_rings(&old_ring, &new_ring, "B".to_string());
        let c_moves = diff_rings(&old_ring, &new_ring, "C".to_string());

        assert!(a_moves.iter().all(|m| m.dst_node_id == "D"));
        assert!(b_moves.iter().all(|m| m.dst_node_id == "D"));
        assert!(c_moves.iter().all(|m| m.dst_node_id == "D"));

        let a_moves_ratio = a_moves.len() as f32 / HASH_RING_VNODES_PER_NODE as f32;
        let b_moves_ratio = b_moves.len() as f32 / HASH_RING_VNODES_PER_NODE as f32;
        let c_moves_ratio = c_moves.len() as f32 / HASH_RING_VNODES_PER_NODE as f32;

        assert!(
            a_moves_ratio > 0.25 && a_moves_ratio < 0.4,
            "new node should move from 25% to 40% of the A vnodes: {}",
            a_moves_ratio
        );
        assert!(
            b_moves_ratio > 0.25 && b_moves_ratio < 0.4,
            "new node should move from 25% to 40% of the B vnodes: {}",
            b_moves_ratio
        );
        assert!(
            c_moves_ratio > 0.25 && c_moves_ratio < 0.4,
            "new node should move from 25% to 40% of the C vnodes: {}",
            c_moves_ratio
        );
    }
}
