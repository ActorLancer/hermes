use alloy::primitives::keccak256;
use thiserror::Error;

#[derive(Debug, Clone)]
pub struct MerkleTree {
    pub root: [u8; 32],
    pub levels: Vec<Vec<[u8; 32]>>,
}

#[derive(Debug, Error)]
pub enum MerkleError {
    #[error("empty leaves")]
    EmptyLeaves,
    #[error("invalid leaf index: {0}")]
    InvalidLeafIndex(usize),
}

pub struct MerkleTreeBuilder;

impl MerkleTreeBuilder {
    pub fn build(leaves: &[[u8; 32]]) -> Result<MerkleTree, MerkleError> {
        if leaves.is_empty() {
            return Err(MerkleError::EmptyLeaves);
        }

        let mut levels = vec![leaves.to_vec()];
        let mut current = leaves.to_vec();

        while current.len() > 1 {
            let mut next = Vec::with_capacity(current.len().div_ceil(2));
            for chunk in current.chunks(2) {
                let left = chunk[0];
                let right = if chunk.len() == 2 { chunk[1] } else { chunk[0] };
                next.push(hash_pair(left, right));
            }
            levels.push(next.clone());
            current = next;
        }

        Ok(MerkleTree {
            root: current[0],
            levels,
        })
    }
}

pub struct MerkleProofGenerator;

impl MerkleProofGenerator {
    pub fn generate(
        tree: &MerkleTree,
        mut leaf_index: usize,
    ) -> Result<Vec<[u8; 32]>, MerkleError> {
        if tree.levels.is_empty() || leaf_index >= tree.levels[0].len() {
            return Err(MerkleError::InvalidLeafIndex(leaf_index));
        }

        let mut proof = Vec::new();
        for level in &tree.levels[..tree.levels.len() - 1] {
            let sibling = if leaf_index.is_multiple_of(2) {
                leaf_index + 1
            } else {
                leaf_index - 1
            };
            let sibling_hash = if sibling < level.len() {
                level[sibling]
            } else {
                level[leaf_index]
            };
            proof.push(sibling_hash);
            leaf_index /= 2;
        }

        Ok(proof)
    }
}

pub struct MerkleProofVerifier;

impl MerkleProofVerifier {
    pub fn verify(leaf: [u8; 32], proof: &[[u8; 32]], root: [u8; 32]) -> bool {
        let mut computed = leaf;
        for sibling in proof {
            computed = hash_pair(computed, *sibling);
        }
        computed == root
    }
}

fn hash_pair(a: [u8; 32], b: [u8; 32]) -> [u8; 32] {
    let (left, right) = if a <= b { (a, b) } else { (b, a) };
    let mut data = [0_u8; 64];
    data[..32].copy_from_slice(&left);
    data[32..].copy_from_slice(&right);
    keccak256(data).into()
}

#[cfg(test)]
mod tests {
    use alloy::primitives::keccak256;

    use super::{MerkleProofGenerator, MerkleProofVerifier, MerkleTreeBuilder};

    #[test]
    fn build_and_verify_proof() {
        let leaves = [
            keccak256("leaf1".as_bytes()).into(),
            keccak256("leaf2".as_bytes()).into(),
            keccak256("leaf3".as_bytes()).into(),
        ];

        let tree = MerkleTreeBuilder::build(&leaves).expect("tree");
        let proof = MerkleProofGenerator::generate(&tree, 1).expect("proof");

        assert!(MerkleProofVerifier::verify(leaves[1], &proof, tree.root));
        assert!(!MerkleProofVerifier::verify(leaves[0], &proof, tree.root));
    }
}
