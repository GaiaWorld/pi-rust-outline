//! 验证结构快照（snapshot）的独立编码、补丁（patch）重放及单文件视图关联。

#![cfg(feature = "json")]

use std::sync::Arc;

use pi_result::{ErrorKind, Stage};
use pi_rust_outline::diff::{DiffInput, DiffOptions};
use pi_rust_outline::inventory::{FileInventory, InventoryEntry, VirtualPath};
use pi_rust_outline::outline::FileOutline;
use pi_rust_outline::serialization::{
    Archive, ArchiveError, ArchiveInput, ArchiveKind, ArchiveLimit, ArchiveLimits, ArchiveRecord,
    ArchiveValue, Codec, CodecError, JsonCodec, ModuleScope, RecordKind, Serializer,
};
use pi_rust_outline::source::{FileVersion, SourceText};
use pi_rust_outline::syntax::{ParsedFile, RustEdition};

const ROOT: u64 = u64::MAX;
const SCOPE: ModuleScope = ModuleScope::Workspace(91);

// 每个发送端和接收端单独构造编解码器（codec）。
fn serializer() -> Serializer<JsonCodec> {
    Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default())
}

// Rust 文件类别由扩展名识别，测试保留实际使用的文件标识（file ID）。
fn file(relative: &str, file_id: u64) -> InventoryEntry {
    InventoryEntry::File {
        path: VirtualPath::new(ROOT, relative).unwrap(),
        file_id,
        rust: None,
    }
}

// 明确登记空目录，避免仅通过文件路径隐式补齐目录。
fn directory(relative: &str) -> InventoryEntry {
    InventoryEntry::Directory {
        path: VirtualPath::new(ROOT, relative).unwrap(),
    }
}

// 从与生产环境相同的文件清单（inventory）出口捕获快照（snapshot）。
fn capture(
    serializer: &Serializer<JsonCodec>,
    scope: ModuleScope,
    snapshot: u64,
    entries: impl IntoIterator<Item = InventoryEntry>,
) -> Archive {
    let inventory = FileInventory::new(entries, []).unwrap();
    serializer
        .capture_module_snapshot(
            scope,
            DiffInput {
                snapshot,
                view: &inventory,
            },
        )
        .unwrap()
}

// 保留档案（archive）的记录顺序，以便核对新增和删除的次序。
fn changes(archive: &Archive) -> Vec<(&str, &str, Option<u64>)> {
    archive
        .records
        .iter()
        .filter(|record| record.kind == RecordKind::Change)
        .map(|record| {
            let path = path_of(record).expect("变化记录包含路径");
            (record.type_name.as_str(), path, file_id_of(record))
        })
        .collect()
}

// 从档案记录借用相对路径。
fn path_of(record: &ArchiveRecord) -> Option<&str> {
    record
        .fields
        .iter()
        .find_map(|field| match (&*field.name, &field.value) {
            ("path", ArchiveValue::Path(path)) => Some(path.relative.as_str()),
            _ => None,
        })
}

// 目录没有文件标识（file ID），文件标识使用十进制文本编码。
fn file_id_of(record: &ArchiveRecord) -> Option<u64> {
    record
        .fields
        .iter()
        .find_map(|field| match (&*field.name, &field.value) {
            ("file_id", ArchiveValue::Id(id)) => Some(id.parse::<u64>().unwrap()),
            _ => None,
        })
}

/// 多成员工作区（workspace）保留空目录。文件路径变化统一用两个端点的增删表达。
#[test]
fn test_workspace_snapshots_round_trip_and_replay_across_versions() {
    let sender = serializer();
    let receiver = serializer();
    let before = capture(
        &sender,
        SCOPE,
        10,
        [
            file("crates/a/src/old/reader.rs", ROOT),
            file("crates/b/src/lib.rs", 7),
            file("Cargo.toml", 8),
            directory("crates/b/examples"),
            InventoryEntry::Directory {
                path: VirtualPath::new(2, "crates/b/examples").unwrap(),
            },
        ],
    );
    let after = capture(
        &sender,
        SCOPE,
        30,
        [
            file("crates/a/src/net/reader.rs", ROOT),
            file("crates/b/src/lib.rs", 7),
            file("crates/b/src/extra.rs", 4),
            directory("crates/b/examples"),
            directory("crates/a/tests"),
        ],
    );
    assert_eq!(before.kind, ArchiveKind::ModuleSnapshot);
    assert_eq!(before.version, 2);
    assert!(before.files.is_empty());
    assert!(before
        .records
        .iter()
        .all(|record| path_of(record) != Some("Cargo.toml")));
    let virtual_roots: Vec<_> = before
        .records
        .iter()
        .filter(|record| record.parent == Some(0))
        .flat_map(|record| &record.fields)
        .filter_map(|field| match &field.value {
            ArchiveValue::Path(path) => Some((path.root_id.as_str(), path.relative.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(virtual_roots, [("2", ""), ("18446744073709551615", "")]);
    let update = sender.capture_module_update(&before, &after, &[]).unwrap();
    let diff = receiver
        .decode(
            &sender.encode(&update.diff).unwrap(),
            Some(ArchiveKind::ModuleDiff),
        )
        .unwrap();
    assert_eq!(
        changes(&diff),
        [
            ("removed", "crates/a/src/old/reader.rs", Some(ROOT)),
            ("removed", "crates/a/src/old", None),
            ("removed", "crates/b/examples", None),
            ("removed", "crates/b", None),
            ("removed", "crates", None),
            ("removed", "", None),
            ("added", "crates/a/src/net", None),
            ("added", "crates/a/src/net/reader.rs", Some(ROOT)),
            ("added", "crates/a/tests", None),
            ("added", "crates/b/src/extra.rs", Some(4)),
        ]
    );
    let remote_before = receiver
        .decode(
            &sender.encode(&before).unwrap(),
            Some(ArchiveKind::ModuleSnapshot),
        )
        .unwrap();
    let remote_patch = receiver
        .decode(
            &sender.encode(&update.patch).unwrap(),
            Some(ArchiveKind::ModulePatch),
        )
        .unwrap();
    let remote_after = receiver.apply_patch(&remote_before, &remote_patch).unwrap();
    assert_eq!(remote_after, after);
    assert_eq!((diff.version, remote_patch.version), (2, 2));
    let packet = sender.encode_transport(&before).unwrap();
    let zipped_before = receiver
        .decode_transport(&packet, Some(before.kind))
        .unwrap();
    let packet = sender.encode_transport(&update.patch).unwrap();
    let zipped_patch = receiver
        .decode_transport(&packet, Some(update.patch.kind))
        .unwrap();
    assert_eq!(
        receiver.apply_patch(&zipped_before, &zipped_patch).unwrap(),
        after
    );
    let backwards = sender.capture_module_update(&after, &before, &[]).unwrap();
    assert_eq!(
        receiver
            .apply_patch(&remote_after, &backwards.patch)
            .unwrap(),
        before
    );
    assert_eq!(remote_before, before);
}

/// 树节点用文件标识（file ID）选择文件视图，文件位置仍按具体修订号（revision）核对。
#[test]
fn test_module_and_file_view_patches_can_be_applied_independently() {
    let sender = serializer();
    let receiver = serializer();
    let scope = ModuleScope::Crate(1);
    let before_tree = capture(&sender, scope, 17, [file("src/cache.rs", 5)]);
    let after_tree = capture(&sender, scope, 21, [file("src/internal/cache.rs", 5)]);
    let parse = |revision, text: &str| {
        let source = SourceText::from_bytes(
            FileVersion {
                file_id: 5,
                revision,
            },
            text.as_bytes().to_vec(),
            1024,
        )
        .unwrap();
        ParsedFile::parse(Arc::new(source), RustEdition::Rust2021)
    };
    let before = parse(1, "pub fn cache() -> u8 { 1 }");
    let after = parse(4, "pub fn cache() -> u16 { 4 }");
    let outline_before = FileOutline::from_parsed(&before);
    let outline_after = FileOutline::from_parsed(&after);
    let tree_patch = sender
        .capture_module_update(&before_tree, &after_tree, &[])
        .unwrap()
        .patch;
    let syntax_patch = sender
        .capture_syntax_update(
            DiffInput {
                snapshot: 17,
                view: &before,
            },
            DiffInput {
                snapshot: 21,
                view: &after,
            },
            DiffOptions::default(),
        )
        .unwrap()
        .patch;
    let outline_patch = sender
        .capture_outline_update(
            DiffInput {
                snapshot: 17,
                view: &outline_before,
            },
            DiffInput {
                snapshot: 21,
                view: &outline_after,
            },
            DiffOptions::default(),
            &[],
        )
        .unwrap()
        .patch;
    let sync = |base: &Archive, patch: &Archive| {
        let remote_base = receiver
            .decode(&sender.encode(base).unwrap(), Some(base.kind))
            .unwrap();
        let remote_patch = receiver
            .decode(&sender.encode(patch).unwrap(), Some(patch.kind))
            .unwrap();
        receiver.apply_patch(&remote_base, &remote_patch).unwrap()
    };
    let tree = sync(&before_tree, &tree_patch);
    let syntax = sync(
        &sender.capture(ArchiveInput::Syntax(before.root())).unwrap(),
        &syntax_patch,
    );
    let outline = sync(
        &sender
            .capture(ArchiveInput::FileOutline(&outline_before))
            .unwrap(),
        &outline_patch,
    );
    let file_node = tree
        .records
        .iter()
        .find(|record| file_id_of(record) == Some(after.key().version.file_id))
        .unwrap();
    assert_eq!(path_of(file_node), Some("src/internal/cache.rs"));
    assert_eq!(tree, after_tree);
    assert_eq!(
        syntax,
        sender.capture(ArchiveInput::Syntax(after.root())).unwrap()
    );
    assert_eq!(
        outline,
        sender
            .capture(ArchiveInput::FileOutline(&outline_after))
            .unwrap()
    );
    assert_eq!(syntax.files[0].file_id, "5");
    assert_eq!(syntax.files[0].revision, "4");
    assert_eq!(syntax.files[0], outline.files[0]);
    let item = outline_after.roots().next().unwrap();
    assert_eq!(item.syntax(&after).unwrap().span(), item.span());
    assert!(item.syntax(&before).is_err());
}

/// 结构相同时，修改时间（modification time）提示可独立发布，补丁无需改变节点。
#[test]
fn test_file_time_changes_are_independent_of_structural_operations() {
    let serializer = serializer();
    let before = capture(&serializer, SCOPE, 11, [file("src/lib.rs", 77)]);
    let after = capture(&serializer, SCOPE, 19, [file("src/lib.rs", 77)]);
    let update = serializer
        .capture_module_update(&before, &after, &[77, 77])
        .unwrap();
    assert_eq!(
        changes(&update.diff),
        [("file_modified_time_changed", "src/lib.rs", Some(77))]
    );
    assert!(changes(&update.patch).is_empty());
    assert_eq!(
        serializer.apply_patch(&before, &update.patch).unwrap(),
        after
    );
    let same = serializer
        .capture_module_update(&before, &before, &[])
        .unwrap();
    assert!(changes(&same.diff).is_empty());
    assert!(changes(&same.patch).is_empty());
    assert_eq!(
        serializer.apply_patch(&before, &same.patch).unwrap(),
        before
    );
    assert_eq!(
        serializer
            .capture_module_update(&before, &after, &[9])
            .unwrap_err()
            .current_context(),
        &ErrorKind::InvalidInput
    );
    assert_eq!(
        serializer
            .capture_module_update(&before, &before, &[77])
            .unwrap_err()
            .current_context(),
        &ErrorKind::InvalidInput
    );

    let constrained = Serializer::new(
        Arc::new(JsonCodec),
        ArchiveLimits {
            entries: 9,
            ..ArchiveLimits::default()
        },
    );
    let before = capture(&constrained, SCOPE, 11, [file("lib.rs", 77)]);
    let after = capture(&constrained, SCOPE, 19, [file("lib.rs", 77)]);
    let once = constrained
        .capture_module_update(&before, &after, &[77])
        .unwrap();
    let repeated = constrained
        .capture_module_update(&before, &after, &[77; 10])
        .unwrap();
    assert_eq!(repeated.diff, once.diff);
    assert_eq!(repeated.patch, once.patch);

    let before = capture(
        &serializer,
        SCOPE,
        11,
        [file("src/a.rs", 1), file("src/b.rs", 2)],
    );
    let after = capture(
        &serializer,
        SCOPE,
        19,
        [file("src/a.rs", 1), file("src/b.rs", 2)],
    );
    let diff = serializer
        .capture_module_update(&before, &after, &[1, 2])
        .unwrap()
        .diff;
    let mut duplicate_path = diff.clone();
    let first_path = duplicate_path.records[1].fields[0].value.clone();
    duplicate_path.records[2].fields[0].value = first_path;

    let mut removed_parent = diff;
    let mut parent = before
        .records
        .iter()
        .find(|row| path_of(row) == Some("src"))
        .unwrap()
        .clone();
    parent.parent = Some(0);
    parent.kind = RecordKind::Change;
    parent.type_name = "removed".into();
    removed_parent.records.insert(1, parent);
    for invalid in [duplicate_path, removed_parent] {
        let mut bytes = Vec::new();
        JsonCodec.encode(&invalid, &mut bytes).unwrap();
        assert!(serializer.encode(&invalid).is_err());
        assert!(serializer
            .decode(&bytes, Some(ArchiveKind::ModuleDiff))
            .is_err());
    }
}

/// 错误类别、同版本冲突、错误旧档案和损坏的补丁均通过生产入口拒绝。
#[test]
fn test_module_patch_checks_scope_tree_structure_and_digests_before_publishing() {
    let serializer = serializer();
    let before = capture(
        &serializer,
        SCOPE,
        1,
        [file("src/gone.rs", 2), file("src/current.rs", 3)],
    );
    let after = capture(&serializer, SCOPE, 2, [file("src/current.rs", 7)]);
    let update = serializer
        .capture_module_update(&before, &after, &[])
        .unwrap();
    assert_eq!(
        serializer
            .apply_patch(&before, &update.diff)
            .unwrap_err()
            .downcast_ref::<ArchiveError>(),
        Some(&ArchiveError::Kind(ArchiveKind::ModuleDiff))
    );
    assert!(matches!(
        serializer.decode(
            &serializer.encode(&update.patch).unwrap(),
            Some(ArchiveKind::ModuleDiff)
        ),
        Err(CodecError::Archive(ArchiveError::Kind(
            ArchiveKind::ModulePatch
        )))
    ));
    let mut wrong_version = before.clone();
    wrong_version.version = 1;
    assert!(matches!(
        serializer.encode(&wrong_version),
        Err(CodecError::Archive(ArchiveError::Version(1)))
    ));
    assert_eq!(
        changes(&update.patch),
        [
            ("removed", "src/gone.rs", Some(2)),
            ("removed", "src/current.rs", Some(3)),
            ("added", "src/current.rs", Some(7)),
        ]
    );
    let wrong_scope = capture(
        &serializer,
        ModuleScope::Crate(91),
        1,
        [file("src/gone.rs", 2), file("src/current.rs", 3)],
    );
    let wrong_tree = capture(
        &serializer,
        SCOPE,
        1,
        [file("src/other.rs", 2), file("src/current.rs", 3)],
    );
    assert_eq!(
        serializer
            .capture_module_update(&before, &wrong_tree, &[])
            .unwrap_err()
            .current_context(),
        &ErrorKind::Conflict
    );
    for wrong in [&wrong_scope, &wrong_tree, &after] {
        assert_eq!(
            serializer
                .apply_patch(wrong, &update.patch)
                .unwrap_err()
                .current_context(),
            &ErrorKind::Conflict
        );
    }
    let mut wrong_parent = after.clone();
    wrong_parent.records.last_mut().unwrap().parent = Some(0);
    assert!(serializer.encode(&wrong_parent).is_err());
    let mut duplicate_file = before.clone();
    let file_id = duplicate_file
        .records
        .last_mut()
        .unwrap()
        .fields
        .iter_mut()
        .find(|field| field.name == "file_id")
        .unwrap();
    file_id.value = ArchiveValue::Id("3".into());
    assert!(serializer.encode(&duplicate_file).is_err());
    let mut wrong_target = update.patch.clone();
    for field in &mut wrong_target.records[0].fields {
        if field.name == "target_digest" {
            field.value = ArchiveValue::Text("0".repeat(64));
        }
    }
    assert_eq!(
        serializer
            .apply_patch(&before, &wrong_target)
            .unwrap_err()
            .current_context(),
        &ErrorKind::Corrupted
    );
    assert_eq!(
        serializer.apply_patch(&before, &update.patch).unwrap(),
        after
    );

    let constrained = Serializer::new(
        Arc::new(JsonCodec),
        ArchiveLimits {
            entries: 1,
            ..ArchiveLimits::default()
        },
    );
    let inventory = FileInventory::new([file("src/current.rs", 7)], []).unwrap();
    let error = constrained
        .capture_module_snapshot(
            SCOPE,
            DiffInput {
                snapshot: 2,
                view: &inventory,
            },
        )
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<ArchiveError>(),
        Some(&ArchiveError::Limit(ArchiveLimit::Entries))
    );

    let small = capture(&serializer, SCOPE, 1, [file("a.rs", 1), file("b.rs", 2)]);
    let large = capture(
        &serializer,
        SCOPE,
        2,
        [file("a.rs", 1), file("b.rs", 2), file("c.rs", 3)],
    );
    let growth = serializer
        .capture_module_update(&small, &large, &[])
        .unwrap();
    let limited_receiver = Serializer::new(
        Arc::new(JsonCodec),
        ArchiveLimits {
            entries: 12,
            ..ArchiveLimits::default()
        },
    );
    let error = limited_receiver
        .apply_patch(&small, &growth.patch)
        .unwrap_err();
    assert_eq!(error.current_context(), &ErrorKind::ResourceExhausted);
    assert_eq!(
        error.downcast_ref::<ArchiveError>(),
        Some(&ArchiveError::Limit(ArchiveLimit::Entries))
    );
    assert_eq!(
        error.downcast_ref::<Stage>().map(|stage| stage.0),
        Some("module_target_tree")
    );

    let mut wrong_digest = serializer
        .capture_module_update(&before, &before, &[])
        .unwrap()
        .patch;
    let target = wrong_digest.records[0]
        .fields
        .iter_mut()
        .find(|field| field.name == "target_digest")
        .unwrap();
    target.value = ArchiveValue::Text("0".repeat(64));
    let mut bytes = Vec::new();
    JsonCodec.encode(&wrong_digest, &mut bytes).unwrap();
    assert!(matches!(
        serializer.encode(&wrong_digest),
        Err(CodecError::Archive(ArchiveError::Record(0)))
    ));
    assert!(matches!(
        serializer.decode(&bytes, Some(ArchiveKind::ModulePatch)),
        Err(CodecError::Archive(ArchiveError::Record(0)))
    ));
    let mut wrong_patch_parent = update.patch;
    wrong_patch_parent.records[1].parent = Some(1);
    for (old, patch, stage) in [
        (&wrong_parent, &wrong_patch_parent, "module_base"),
        (&before, &wrong_patch_parent, "module_patch"),
    ] {
        let error = serializer.apply_patch(old, patch).unwrap_err();
        assert_eq!(
            error.downcast_ref::<Stage>().map(|stage| stage.0),
            Some(stage)
        );
    }
}

/// 不相干的工作区节点增加时，单次相同变化的编码大小保持不变。
#[test]
fn test_module_diff_and_patch_wire_size_follows_only_changed_nodes() {
    let serializer = serializer();
    let run = |unchanged| {
        let entries = |new| {
            let files =
                (0..unchanged).map(|id| file(&format!("crates/large/src/模块{id:05}.rs"), id + 10));
            files.chain([file(
                if new {
                    "crates/app/src/new.rs"
                } else {
                    "crates/app/src/old.rs"
                },
                1,
            )])
        };
        let before = capture(&serializer, SCOPE, 1, entries(false));
        let after = capture(&serializer, SCOPE, 2, entries(true));
        let update = serializer
            .capture_module_update(&before, &after, &[])
            .unwrap();
        assert_eq!(
            serializer.apply_patch(&before, &update.patch).unwrap(),
            after
        );
        (
            serializer.encode(&before).unwrap().len(),
            serializer.encode(&update.diff).unwrap().len(),
            serializer.encode(&update.patch).unwrap().len(),
        )
    };
    let (_, small_diff, small_patch) = run(8);
    let (large_base, large_diff, large_patch) = run(6_000);
    assert_eq!((small_diff, small_patch), (large_diff, large_patch));
    assert!(large_base > 1024 * 1024);
    assert!(large_diff < large_base / 100);
    assert!(large_patch < large_base / 100);
}
