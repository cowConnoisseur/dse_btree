use super::*;
use crate::format::{self, BasicFormat, CpeFormat};
use crate::node::ops::InnerROOps;
use crate::slotted::NodeType;

#[test]
fn insert_and_get_values() {
    let bm = SimpleBufferManager::new();
    let tree: BTree<BasicFormat> = BTree::new(bm).expect("create tree");

    tree.insert(b"a", b"one").expect("insert a");
    tree.insert(b"b", b"two").expect("insert b");
    tree.insert(b"c", b"three").expect("insert c");

    let mut out = Vec::new();
    assert!(tree.get(b"a", &mut out).0);
    assert_eq!(out, b"one");
    assert!(tree.get(b"b", &mut out).0);
    assert_eq!(out, b"two");
    assert!(tree.get(b"c", &mut out).0);
    assert_eq!(out, b"three");
    assert!(!tree.get(b"d", &mut out).0);
    assert!(out.is_empty());
}

#[test]
fn overwrite_existing_key() {
    let bm = SimpleBufferManager::new();
    let tree: BTree<BasicFormat> = BTree::new(bm).expect("create tree");

    tree.insert(b"k", b"old").expect("insert old");
    tree.insert(b"k", b"new").expect("insert new");

    let mut out = Vec::new();
    assert!(tree.get(b"k", &mut out).0);
    assert_eq!(out, b"new");
}

#[test]
fn root_split_and_lookup() {
    let bm = SimpleBufferManager::new();
    let tree: BTree<BasicFormat> = BTree::new(bm).expect("create tree");

    let root = tree.root();
    let guard = tree.bm.fix_read(root);
    assert_eq!(read_node_type(&guard.view()), NodeType::Leaf as u8);

    let mut i = 0u8;
    loop {
        let key = [i, i, i, i];
        let value = [0x55u8; 64];
        tree.insert(&key, &value).expect("insert");

        let root = tree.root();
        let guard = tree.bm.fix_read(root);
        if read_node_type(&guard.view()) == NodeType::Inner as u8 {
            break;
        }

        i += 1;
    }

    let root = tree.root();
    let guard = tree.bm.fix_read(root);
    assert_eq!(read_node_type(&guard.view()), NodeType::Inner as u8);

    let post_key = [0xFF, 0xEE, 0xDD, 0xCC];
    let post_value = [0x99u8; 64];
    tree.insert(&post_key, &post_value)
        .expect("insert after split");

    // spot-check lookups
    let mut out = Vec::new();
    let mid = i / 2;
    assert!(tree.get(&[0u8; 4], &mut out).0);
    assert_eq!(out, [0x55u8; 64]);
    assert!(tree.get(&[mid, mid, mid, mid], &mut out).0);
    assert_eq!(out, [0x55u8; 64]);
    assert!(tree.get(&[i, i, i, i], &mut out).0);
    assert_eq!(out, [0x55u8; 64]);
    assert!(tree.get(&post_key, &mut out).0);
    assert_eq!(out, post_value);
}

#[test]
fn leaf_compacts_on_fragmentation() {
    let bm = SimpleBufferManager::new();
    let tree: BTree<BasicFormat> = BTree::new(bm).expect("create tree");

    let v_small = vec![0x11u8; 1000];
    tree.insert(b"a", &v_small).expect("insert a");
    tree.insert(b"b", &v_small).expect("insert b");
    tree.insert(b"c", &v_small).expect("insert c");

    let root = tree.root();
    let guard = tree.bm.fix_read(root);
    assert_eq!(read_node_type(&guard.view()), NodeType::Leaf as u8);

    let v_large = vec![0x22u8; 1500];
    tree.insert(b"b", &v_large).expect("overwrite b");

    let mut out = Vec::new();
    assert!(tree.get(b"b", &mut out).0);
    assert_eq!(out, v_large);
    assert!(tree.get(b"a", &mut out).0);
    assert_eq!(out, v_small);
    assert!(tree.get(b"c", &mut out).0);
    assert_eq!(out, v_small);
}

#[test]
fn eager_splitting_while_descending() {
    let bm = SimpleBufferManager::new();
    let tree: BTree<BasicFormat> = BTree::new(bm).expect("create tree");

    let count = 20_000u32;
    for i in 0..count {
        let key = i.to_be_bytes();
        let value = [0xA5u8; 32];
        tree.insert(&key, &value).expect("insert");
    }

    let root = tree.root();
    let guard = tree.bm.fix_read(root);
    assert_eq!(read_node_type(&guard.view()), NodeType::Inner as u8);

    let sp = SlottedPageRO::<<BasicFormat as format::NodeFormat>::InnerLayout>::new(guard.view());
    let inner = BasicFormat::inner_ro(sp);
    assert!(
        inner.entry_count() > 1,
        "expected multiple separators at root"
    );
    println!("Root has {} entries", inner.entry_count());

    let mut out = Vec::new();
    for i in [0u32, count / 3, count / 2, count - 1] {
        assert!(tree.get(&i.to_be_bytes(), &mut out).0);
        assert_eq!(out, [0xA5u8; 32]);
    }
}

#[test]
fn cpe_format_insert_get_and_split() {
    let bm = SimpleBufferManager::new();
    let tree: BTree<CpeFormat> = BTree::new(bm).expect("create CPE tree");

    let mut out = Vec::new();
    for i in 0..4000u32 {
        let key = format!("user:{:08}", i).into_bytes();
        let value = format!("value-{i}").into_bytes();
        tree.insert(&key, &value).expect("insert");
    }

    for i in [0u32, 17, 999, 2048, 3999] {
        let key = format!("user:{:08}", i).into_bytes();
        let expected = format!("value-{i}").into_bytes();
        assert!(tree.get(&key, &mut out).0);
        assert_eq!(out, expected);
    }

    let root = tree.root();
    let guard = tree.bm.fix_read(root);
    println!("CPE tree string:\n{}", tree.debug_root_string());
    assert_eq!(read_node_type(&guard.view()), NodeType::Inner as u8);
}
