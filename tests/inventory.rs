//! 通过公开接口（API）验证虚拟路径（virtual path）与文件清单（inventory）。
//! 夹具（fixture）在内存中构造，列齐范围（complete directory scope）由各用例显式提交。

use std::collections::HashSet;
use std::error::Error;
use std::ptr;

use pi_rust_outline::inventory::{
    FileInventory, InventoryEntry, InventoryError, InventoryLookup, VirtualPath, VirtualPathError,
};
use pi_rust_outline::source::{FileVersion, SourceText};

/// 构造用例提供的合法虚拟路径（virtual path）。
fn path(root_id: u64, relative: &str) -> VirtualPath {
    VirtualPath::new(root_id, relative).expect("夹具路径合法")
}

/// 声明目录，后续由 `FileInventory::new` 验证登记。
fn directory(root_id: u64, relative: &str) -> InventoryEntry {
    InventoryEntry::Directory {
        path: path(root_id, relative),
    }
}

/// 声明文件标识（file ID）和可选的 Rust 标记。
fn file(root_id: u64, relative: &str, file_id: u64, rust: Option<bool>) -> InventoryEntry {
    InventoryEntry::File {
        path: path(root_id, relative),
        file_id,
        rust,
    }
}

// @trace 1
/// `VirtualPath` 持有原样 UTF-8，根标识（root ID）、大小写和不同 Unicode 拼写均参与身份比较。
#[test]
fn test_virtual_paths_preserve_root_and_original_spelling() {
    let root = path(0, "");
    assert_eq!(root.root_id(), 0);
    assert_eq!(root.relative(), "");
    assert_ne!(root, path(u64::MAX, ""));

    let original = String::from("C:/库/目录\\格式.rs");
    let owned = path(0, &original);
    drop(original);
    assert_eq!(
        owned.relative().as_bytes(),
        "C:/库/目录\\格式.rs".as_bytes()
    );

    let composed = path(0, "é.rs");
    let decomposed = path(0, "e\u{301}.rs");
    assert_ne!(composed, decomposed);
    assert!(path(0, "A.rs") < path(0, "a.rs"));
    assert!(path(0, "z.rs") < path(1, ""));
    let distinct = HashSet::from([composed.clone(), decomposed, path(1, "é.rs")]);
    assert_eq!(distinct.len(), 3);
    assert!(distinct.contains(&path(0, "é.rs")));
}

// @trace 2
/// `VirtualPath::new` 报告首个不合法路径段或 NUL 的原始字节位置，含多字节字符和尾端空段。
#[test]
fn test_virtual_paths_reject_noncanonical_segments_with_byte_offsets() {
    for (relative, offset) in [
        ("/lib.rs", 0),
        (".", 0),
        ("..", 0),
        ("src//lib.rs", 4),
        ("中/./lib.rs", 4),
        ("中/../lib.rs", 4),
        ("中/part\0/leaf", 8),
        ("路径/尾/", 11),
        ("中/../a\0", 4),
    ] {
        assert_eq!(
            VirtualPath::new(2, relative),
            Err(VirtualPathError { offset }),
            "{relative:?}",
        );
    }
}

// @trace 3
/// `InventoryEntry::is_rust_source` 按目录、显式标记、文件名末段的先后语义返回类别。
#[test]
fn test_rust_classification_uses_explicit_markers_and_file_names() {
    let cases = [
        (file(0, "lib.rs", 0, None), true),
        (file(0, "DATA.RS", 1, None), false),
        (file(0, ".rs", 2, None), true),
        (file(0, "data.txt", 3, Some(true)), true),
        (file(0, "skip.rs", 4, Some(false)), false),
        (file(0, "assets.rs/README", 5, None), false),
        (directory(0, "目录.rs"), false),
    ];
    let inventory = FileInventory::new(cases.iter().map(|(entry, _)| entry.clone()), []).unwrap();
    for (entry, is_rust) in cases {
        let InventoryLookup::Listed(listed) = inventory.lookup(entry.path()) else {
            panic!("应找到已登记条目 {entry:?}");
        };
        assert_eq!(listed, &entry);
        assert_eq!(listed.is_rust_source(), is_rust, "{entry:?}");
    }
}

// @trace 4
/// `FileInventory::new` 去重并补足祖先目录。
/// 不同输入顺序保留相同的清单条目（inventory entry）。
/// `entries`、`lookup` 和 `path_of` 可借用相应的同一对象。
/// 根标识（root ID）取 `2` 和 `10`，用于区分数值排序与文本排序。
#[test]
fn test_inventory_keeps_ordered_entries_and_borrows_its_own_paths() {
    let entries = [
        file(10, "src/lib.rs", 71, None),
        file(2, "src/z.rs", 0, None),
        directory(2, "empty"),
        file(2, "src/a/中.rs", u64::MAX, Some(true)),
        directory(2, "src"),
        file(2, "src/z.rs", 0, None),
        directory(2, "empty"),
    ];
    let first = FileInventory::new(entries.clone(), []).unwrap();
    let reversed = FileInventory::new(entries.into_iter().rev(), []).unwrap();
    let expected = [
        directory(2, ""),
        directory(2, "empty"),
        directory(2, "src"),
        directory(2, "src/a"),
        file(2, "src/a/中.rs", u64::MAX, Some(true)),
        file(2, "src/z.rs", 0, None),
        directory(10, ""),
        directory(10, "src"),
        file(10, "src/lib.rs", 71, None),
    ];
    for inventory in [&first, &reversed] {
        assert!(inventory.entries().eq(expected.iter()));
        for entry in inventory.entries() {
            let lookup = {
                let query = entry.path().clone();
                inventory.lookup(&query)
            };
            let InventoryLookup::Listed(found) = lookup else {
                panic!("应定位清单中的条目 {entry:?}");
            };
            assert!(ptr::eq(entry, found));
            if let InventoryEntry::File { file_id, path, .. } = found {
                assert!(ptr::eq(inventory.path_of(*file_id).unwrap(), path));
            }
        }
        assert_eq!(inventory.path_of(3), None);
    }
}

// @trace 5
/// `lookup` 以目录子树为列齐范围（complete directory scope），区分缺失、未知与未登记的根。
/// 空的文件清单（inventory）、空目录、推导目录和相似路径前缀各自有明确结果。
#[test]
fn test_lookup_uses_complete_directory_scopes_and_path_boundaries() {
    let empty = FileInventory::new([], []).unwrap();
    assert_eq!(empty.entries().count(), 0);
    assert_eq!(empty.lookup(&path(0, "")), InventoryLookup::OutsideRoots);
    assert_eq!(empty.path_of(0), None);

    let entries = [
        file(0, "src/codec.rs", 0, None),
        directory(0, "src/codec"),
        directory(0, "empty"),
        directory(1, ""),
        directory(2, "src/codec"),
    ];
    let waiting = FileInventory::new(entries.clone(), []).unwrap();
    let confirmed =
        FileInventory::new(entries, [path(0, "src"), path(1, ""), path(0, "src")]).unwrap();
    let codec = path(0, "src/codec/mod.rs");
    assert_eq!(waiting.lookup(&codec), InventoryLookup::Unknown);
    assert_eq!(confirmed.lookup(&codec), InventoryLookup::Missing);
    assert_eq!(
        confirmed.lookup(&path(0, "src2/codec.rs")),
        InventoryLookup::Unknown,
    );
    assert_eq!(
        confirmed.lookup(&path(0, "empty/z.rs")),
        InventoryLookup::Unknown,
    );
    assert_eq!(
        confirmed.lookup(&path(1, "any/depth/test.rs")),
        InventoryLookup::Missing,
    );
    assert_eq!(
        confirmed.lookup(&path(2, "src/codec/mod.rs")),
        InventoryLookup::Unknown,
    );
    assert_eq!(
        confirmed.lookup(&path(3, "src/codec.rs")),
        InventoryLookup::OutsideRoots,
    );
    assert_eq!(
        confirmed.lookup(&path(0, "src/codec.rs")),
        InventoryLookup::Listed(&file(0, "src/codec.rs", 0, None)),
    );
}

// @trace 6
/// `FileInventory::new` 对冲突路径报告涉及的路径，对重复文件标识（file ID）报告两处。
/// 文件充当祖先在不同提交顺序下均被拒绝。
#[test]
fn test_inventory_rejects_conflicting_paths_and_file_ids() {
    for (entries, conflicting_path) in [
        (vec![file(0, "", 0, None)], path(0, "")),
        (
            vec![file(0, "src.rs", 0, None), directory(0, "src.rs")],
            path(0, "src.rs"),
        ),
        (
            vec![file(0, "lib.rs", 0, None), file(0, "lib.rs", 1, None)],
            path(0, "lib.rs"),
        ),
        (
            vec![file(0, "lib.rs", 0, None), file(0, "lib.rs", 0, Some(true))],
            path(0, "lib.rs"),
        ),
        (
            vec![file(0, "a", 0, None), file(0, "a/b/lib.rs", 1, None)],
            path(0, "a"),
        ),
    ] {
        for order in [entries.clone(), entries.into_iter().rev().collect()] {
            assert_eq!(
                FileInventory::new(order, []).unwrap_err(),
                InventoryError::ConflictingEntry {
                    path: conflicting_path.clone(),
                },
            );
        }
    }
    let error = FileInventory::new(
        [
            file(1, "src/lib.rs", 23, None),
            file(0, "src/lib.rs", 23, None),
        ],
        [],
    )
    .unwrap_err();
    let InventoryError::DuplicateFileId {
        file_id,
        first,
        second,
    } = error
    else {
        panic!("应报告共享标识的两条路径");
    };
    assert_eq!(file_id, 23);
    let mut paths = [first, second];
    paths.sort();
    assert_eq!(paths, [path(0, "src/lib.rs"), path(1, "src/lib.rs")]);
}

// @trace 7
/// 无效的列齐范围（complete directory scope）返回准确路径，先前的 `FileInventory` 仍可读。
/// 文件改名后，新的 `FileInventory` 可按同一 `FileVersion::file_id` 关联独立提交的源码文本（source text）。
#[test]
fn test_inventory_validates_complete_directories_and_keeps_previous_inventory() {
    let source = SourceText::from_bytes(
        FileVersion {
            file_id: 0,
            revision: 1,
        },
        b"mod codec;".to_vec(),
        10,
    )
    .unwrap();
    let before =
        FileInventory::new([file(0, "old.rs", source.version().file_id, None)], []).unwrap();
    for bad_scope in [path(0, "src/new.rs"), path(0, "missing"), path(3, "")] {
        assert_eq!(
            FileInventory::new([file(0, "src/new.rs", 0, None)], [bad_scope.clone()]).unwrap_err(),
            InventoryError::InvalidCompleteDirectory { path: bad_scope },
        );
        assert_eq!(
            before.path_of(source.version().file_id),
            Some(&path(0, "old.rs"))
        );
    }
    let after = FileInventory::new([file(0, "src/new.rs", 0, None)], [path(0, "src")]).unwrap();
    assert_eq!(
        after.path_of(source.version().file_id),
        Some(&path(0, "src/new.rs"))
    );
    assert_eq!(
        before.path_of(source.version().file_id),
        Some(&path(0, "old.rs"))
    );
    assert_eq!(source.text(), "mod codec;");
}

// @trace 8
/// 通过标准错误特征（trait）格式化公开错误（error），核对消息中的位置和冲突值。
/// 错误消息单行显示含换行的路径。文件清单（inventory）和返回的只读借用满足 `Send + Sync`。
#[test]
fn test_error_messages_keep_structured_values_and_results_are_shareable() {
    /// 通过编译期类型约束核对只读共享所需的特征（trait）。
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<VirtualPath>();
    assert_send_sync::<InventoryEntry>();
    assert_send_sync::<FileInventory>();
    assert_send_sync::<InventoryLookup<'static>>();

    let invalid = VirtualPath::new(0, "库//src").unwrap_err();
    let error: &dyn Error = &invalid;
    assert!(error.to_string().contains("字节偏移 4"));

    let left = path(87, "a\nb.rs");
    let right = path(91, "另一个.rs");
    let right_label = format!("根 91 的路径 {:?}", right.relative());
    let errors = [
        (
            InventoryError::ConflictingEntry { path: left.clone() },
            vec![
                "冲突".to_owned(),
                "根标识 87".to_owned(),
                format!("{:?}", left.relative()),
            ],
        ),
        (
            InventoryError::DuplicateFileId {
                file_id: 38,
                first: left,
                second: right.clone(),
            },
            vec![
                "文件标识 38".to_owned(),
                "根 87 的路径 \"a\\nb.rs\"".to_owned(),
                right_label,
            ],
        ),
        (
            InventoryError::InvalidCompleteDirectory {
                path: right.clone(),
            },
            vec![
                "列齐".to_owned(),
                "根标识 91".to_owned(),
                format!("{:?}", right.relative()),
            ],
        ),
    ];
    for (error, fragments) in errors {
        let error: &dyn Error = &error;
        let message = error.to_string();
        assert_eq!(message.lines().count(), 1);
        for fragment in fragments {
            assert!(
                message.contains(&fragment),
                "{message:?} 应包含 {fragment:?}"
            );
        }
    }
}
