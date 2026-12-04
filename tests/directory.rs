//! 通过公开接口（API）检验目录大纲（directory outline）的路径、状态和同源共享。
//! 用例在内存中登记条目，经下层稳定接口准备原文和单文件大纲（file outline）。
#![cfg(feature = "syntax")]

use std::cell::Cell;
use std::ptr;
use std::sync::{Arc, Weak};

use pi_rust_outline::directory::{DirectoryOutline, DirectoryOutlineError};
use pi_rust_outline::inventory::{FileInventory, InventoryEntry, InventoryLookup, VirtualPath};
use pi_rust_outline::outline::FileOutline;
use pi_rust_outline::source::{FileVersion, SourceInputError, SourceText};
use pi_rust_outline::submission::{FileContentStatus, SourceSession, SourceSessionError};
use pi_rust_outline::syntax::RustEdition;

/// 按测试指定的根和相对路径构造虚拟路径（virtual path）。
fn path(root_id: u64, relative: &str) -> VirtualPath {
    VirtualPath::new(root_id, relative).expect("测试路径合法")
}

/// 为文件构造有已知身份的清单条目（inventory entry），可显式覆盖按后缀推定的类别。
fn file(root_id: u64, relative: &str, file_id: u64, rust: Option<bool>) -> InventoryEntry {
    InventoryEntry::File {
        path: path(root_id, relative),
        file_id,
        rust,
    }
}

/// 从测试条目建立调用方与输入会话（input session）可共享的文件清单（inventory）。
fn inventory(entries: impl IntoIterator<Item = InventoryEntry>) -> Arc<FileInventory> {
    Arc::new(FileInventory::new(entries, []).expect("测试清单合法"))
}

/// 为状态与错误用例建立已登记单文件且未提交内容的输入会话（input session）。
fn one_file() -> (Arc<FileInventory>, SourceSession, VirtualPath) {
    let inventory = inventory([file(0, "src/lib.rs", 0, None)]);
    let session = SourceSession::new(Arc::clone(&inventory), 128);
    (inventory, session, path(0, "src/lib.rs"))
}

/// 文件标识（file ID）与修订号（revision）独立设置，包含合法的零值。
fn version(file_id: u64, revision: u64) -> FileVersion {
    FileVersion { file_id, revision }
}

// @trace 1
/// 经 `capture`、`roots` 和条目导航核对空清单、多根、先序（preorder）及原条目身份。
/// 路径中含原始 UTF-8、相似前缀、显式空目录和由祖先补齐的目录。
#[test]
fn test_virtual_roots_and_segment_preorder() {
    let empty = inventory([]);
    let session = SourceSession::new(Arc::clone(&empty), 128);
    let view = DirectoryOutline::capture(&empty, &session, []).unwrap();
    assert!(view.roots().next().is_none());
    assert!(view.node(&path(0, "")).is_none());

    let inventory = inventory([
        file(u64::MAX, "src/a/leaf.rs", 5, None),
        file(0, "src/é.rs", 4, None),
        file(0, "src/a.rs", 3, None),
        InventoryEntry::Directory {
            path: path(0, "src/empty"),
        },
        file(0, "src/a-/other.rs", 2, None),
        file(0, "src/a/leaf.rs", 1, None),
        file(0, "src/Z.rs", 0, None),
        InventoryEntry::Directory { path: path(7, "") },
    ]);
    let session = SourceSession::new(Arc::clone(&inventory), 128);
    let view = DirectoryOutline::capture(&inventory, &session, []).unwrap();
    let roots: Vec<_> = view.roots().collect();
    assert_eq!(
        roots
            .iter()
            .map(|root| root.entry().path())
            .collect::<Vec<_>>(),
        [&path(0, ""), &path(7, ""), &path(u64::MAX, "")],
    );
    assert!(roots.iter().all(|root| root.parent().is_none()));
    assert!(roots[1].children().next().is_none());
    assert!(roots[1].descendants().next().is_none());

    let expected = [
        "src",
        "src/Z.rs",
        "src/a",
        "src/a/leaf.rs",
        "src/a-",
        "src/a-/other.rs",
        "src/a.rs",
        "src/empty",
        "src/é.rs",
    ];
    let actual: Vec<_> = roots[0]
        .descendants()
        .map(|node| node.entry().path().relative())
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(
        roots[0]
            .children()
            .map(|node| node.entry().path().relative())
            .collect::<Vec<_>>(),
        ["src"],
    );
    let src = view.node(&path(0, "src")).unwrap();
    assert_eq!(
        src.children()
            .map(|node| node.entry().path().relative())
            .collect::<Vec<_>>(),
        [
            "src/Z.rs",
            "src/a",
            "src/a-",
            "src/a.rs",
            "src/empty",
            "src/é.rs"
        ],
    );
    let ancestor = view.node(&path(0, "src/a")).unwrap();
    let leaf = view.node(&path(0, "src/a/leaf.rs")).unwrap();
    assert!(ptr::eq(leaf.parent().unwrap().entry(), ancestor.entry()));
    assert!(ptr::eq(ancestor.parent().unwrap().entry(), src.entry()));
    let sibling = view.node(&path(0, "src/a.rs")).unwrap();
    assert!(ptr::eq(sibling.parent().unwrap().entry(), src.entry()));
    assert_eq!(
        ancestor
            .descendants()
            .map(|node| node.entry().path().relative())
            .collect::<Vec<_>>(),
        ["src/a/leaf.rs"],
    );
    let same_name = view.node(&path(u64::MAX, "src/a/leaf.rs")).unwrap();
    assert_eq!(
        same_name.parent().unwrap().entry().path(),
        &path(u64::MAX, "src/a")
    );
    assert!(!ptr::eq(leaf.entry(), same_name.entry()));
    for relative in ["src/a/leaf.rs", "src/empty"] {
        let terminal = view.node(&path(0, relative)).unwrap();
        assert!(terminal.children().next().is_none());
        assert!(terminal.descendants().next().is_none());
    }
    assert!(view.node(&path(0, "src/É.rs")).is_none());
    assert!(view.node(&path(1, "src/a/leaf.rs")).is_none());
    for entry in inventory.entries() {
        let observed = view.node(entry.path()).unwrap().entry();
        assert!(
            matches!(inventory.lookup(entry.path()), InventoryLookup::Listed(original) if ptr::eq(original, observed))
        );
    }
}

// @trace 2
/// 经 `content` 读取五种文件内容状态（file content status），保留接收进度和两种编码错误的原始偏移。
/// 显式 Rust 标记允许无后缀的文件，明确排除的文件和目录没有内容。
#[test]
fn test_captured_file_content_states() {
    let inventory = inventory([
        file(0, "src/template", 0, Some(true)),
        file(0, "src/excluded.rs", 1, Some(false)),
    ]);
    let mut session = SourceSession::new(Arc::clone(&inventory), 128);
    let file_path = path(0, "src/template");
    let declared = DirectoryOutline::capture(&inventory, &session, []).unwrap();
    let content = declared.node(&file_path).unwrap().content().unwrap();
    assert_eq!(content.latest, FileContentStatus::Declared);
    assert!(content.published.is_none());
    assert!(declared.node(&path(0, "src")).unwrap().content().is_none());
    assert!(declared
        .node(&path(0, "src/excluded.rs"))
        .unwrap()
        .content()
        .is_none());
    assert!(declared
        .node(&file_path)
        .unwrap()
        .file_outline(RustEdition::Rust2021)
        .is_none());

    let first = version(0, 0);
    let source = session.submit(first, b"mod live;".to_vec()).unwrap();
    let published = DirectoryOutline::capture(&inventory, &session, []).unwrap();
    let content = published.node(&file_path).unwrap().content().unwrap();
    assert_eq!(
        content.latest,
        FileContentStatus::Published { version: first }
    );
    assert!(Arc::ptr_eq(content.published.unwrap(), &source));

    let next = version(0, 1);
    session.begin(next, Some(9)).unwrap();
    session.push_chunk(next, 0, b"mo").unwrap();
    let receiving = DirectoryOutline::capture(&inventory, &session, []).unwrap();
    let content = receiving.node(&file_path).unwrap().content().unwrap();
    assert_eq!(
        content.latest,
        FileContentStatus::Receiving {
            version: next,
            expected_bytes: Some(9),
            received_bytes: 2
        },
    );
    assert!(Arc::ptr_eq(content.published.unwrap(), &source));

    for (revision, invalid_byte, error_len) in [(2, 0xff, Some(1)), (3, 0xc3, None)] {
        let invalid = version(0, revision);
        assert_eq!(
            session.submit(invalid, vec![b'a', invalid_byte]).err(),
            Some(SourceSessionError::Input(SourceInputError::InvalidUtf8 {
                valid_up_to: 1,
                error_len
            })),
        );
        let failed = DirectoryOutline::capture(&inventory, &session, []).unwrap();
        let content = failed.node(&file_path).unwrap().content().unwrap();
        assert_eq!(
            content.latest,
            FileContentStatus::InvalidUtf8 {
                version: invalid,
                valid_up_to: 1,
                error_len
            },
        );
        assert!(Arc::ptr_eq(content.published.unwrap(), &source));
    }

    let unavailable = version(0, 4);
    session
        .mark_unavailable(unavailable, "读取中断".to_owned())
        .unwrap();
    let failed = DirectoryOutline::capture(&inventory, &session, []).unwrap();
    let content = failed.node(&file_path).unwrap().content().unwrap();
    assert_eq!(
        content.latest,
        FileContentStatus::Unavailable {
            version: unavailable,
            reason: "读取中断"
        },
    );
    assert!(Arc::ptr_eq(content.published.unwrap(), &source));
}

// @trace 3
/// `capture` 的结果只借用清单。输入会话（input session）可继续发布并释放，
/// 早先捕获的目录大纲（directory outline）仍保留原状态和同一单文件大纲（file outline）。
#[test]
fn test_later_publication_preserves_captured_status_and_shared_objects() {
    let (inventory, mut session, file_path) = one_file();
    let edition = RustEdition::Rust2021;
    let original = session.submit(version(0, 0), b"mod old;".to_vec()).unwrap();
    let original_outline = Arc::new(FileOutline::parse(Arc::clone(&original), edition));
    let unavailable = version(0, 1);
    session
        .mark_unavailable(unavailable, "暂不可读\n原因保留".to_owned())
        .unwrap();
    let old =
        DirectoryOutline::capture(&inventory, &session, [Arc::clone(&original_outline)]).unwrap();

    let latest = version(0, 8);
    let replacement = session.submit(latest, b"mod new;".to_vec()).unwrap();
    let replacement_outline = Arc::new(FileOutline::parse(Arc::clone(&replacement), edition));
    let new = DirectoryOutline::capture(&inventory, &session, [Arc::clone(&replacement_outline)])
        .unwrap();
    drop(session);

    let old_node = old.node(&file_path).unwrap();
    let old_content = old_node.content().unwrap();
    assert_eq!(
        old_content.latest,
        FileContentStatus::Unavailable {
            version: unavailable,
            reason: "暂不可读\n原因保留"
        },
    );
    assert!(Arc::ptr_eq(old_content.published.unwrap(), &original));
    let retained = Arc::clone(old_node.file_outline(edition).unwrap());
    drop(old);
    assert!(Arc::ptr_eq(&retained, &original_outline));
    assert!(ptr::eq(retained.source(), original.as_ref()));

    let new_node = new.node(&file_path).unwrap();
    let new_content = new_node.content().unwrap();
    assert_eq!(
        new_content.latest,
        FileContentStatus::Published { version: latest }
    );
    assert!(Arc::ptr_eq(new_content.published.unwrap(), &replacement));
    assert!(Arc::ptr_eq(
        new_node.file_outline(edition).unwrap(),
        &replacement_outline
    ));
}

// @trace 4
/// `file_outline` 逐文件按 Rust 版本（edition）借用原大纲及其语法诊断（syntax diagnostic）。
/// 输入跨两根且顺序打乱，两种 Rust 版本可共同使用同一份有语法错误的源码。
#[test]
fn test_selects_original_outline_by_file_and_edition() {
    let inventory = inventory([file(0, "lib.rs", 0, None), file(1, "lib.rs", 1, None)]);
    let mut session = SourceSession::new(Arc::clone(&inventory), 128);
    let source = session
        .submit(
            version(0, 2),
            b"fn broken() { let _ = ; } fn after() {}".to_vec(),
        )
        .unwrap();
    let other = session
        .submit(version(1, 2), b"pub struct Other;".to_vec())
        .unwrap();
    let rust_2021 = Arc::new(FileOutline::parse(
        Arc::clone(&source),
        RustEdition::Rust2021,
    ));
    let rust_2024 = Arc::new(FileOutline::parse(
        Arc::clone(&source),
        RustEdition::Rust2024,
    ));
    let other_outline = Arc::new(FileOutline::parse(other, RustEdition::Rust2021));
    let view = DirectoryOutline::capture(
        &inventory,
        &session,
        [
            Arc::clone(&rust_2024),
            Arc::clone(&other_outline),
            Arc::clone(&rust_2021),
        ],
    )
    .unwrap();

    let item = view.node(&path(0, "lib.rs")).unwrap();
    for provided in [&rust_2021, &rust_2024] {
        assert!(!provided.diagnostics().is_empty());
        let borrowed = item.file_outline(provided.key().edition).unwrap();
        assert!(Arc::ptr_eq(borrowed, provided));
        assert!(ptr::eq(borrowed.source(), source.as_ref()));
        assert!(ptr::eq(borrowed.diagnostics(), provided.diagnostics()));
        assert_eq!(borrowed.roots().count(), 2);
    }
    assert!(item.file_outline(RustEdition::Rust2015).is_none());
    let other_item = view.node(&path(1, "lib.rs")).unwrap();
    assert!(Arc::ptr_eq(
        other_item.file_outline(RustEdition::Rust2021).unwrap(),
        &other_outline
    ));
    assert!(other_item.file_outline(RustEdition::Rust2024).is_none());
}

// @trace 5
/// `capture` 比较文件清单（inventory）对象，拒绝内容相等的另一份清单。
/// 成功对照验证能够观察到调用方的两处迭代（iteration）操作。
#[test]
fn test_checks_inventory_before_starting_outline_input() {
    /// 观察输入被转换为迭代器（iterator）的次数。
    struct ObservedInput<'a> {
        conversions: &'a Cell<u32>,
        advances: &'a Cell<u32>,
    }

    /// 空输入也记录库是否请求了第一项。
    struct ObservedIterator<'a>(&'a Cell<u32>);

    impl<'a> IntoIterator for ObservedInput<'a> {
        type Item = Arc<FileOutline>;
        type IntoIter = ObservedIterator<'a>;

        fn into_iter(self) -> Self::IntoIter {
            self.conversions.set(self.conversions.get() + 1);
            ObservedIterator(self.advances)
        }
    }

    impl Iterator for ObservedIterator<'_> {
        type Item = Arc<FileOutline>;

        fn next(&mut self) -> Option<Self::Item> {
            self.0.set(self.0.get() + 1);
            None
        }
    }

    let (inventory, session, _) = one_file();
    let (other, _, _) = one_file();
    assert!(inventory.entries().eq(other.entries()));
    assert!(!Arc::ptr_eq(&inventory, &other));
    let conversions = Cell::new(0);
    let advances = Cell::new(0);
    let input = || ObservedInput {
        conversions: &conversions,
        advances: &advances,
    };
    let error = DirectoryOutline::capture(&other, &session, input())
        .err()
        .unwrap();
    assert_eq!(error, DirectoryOutlineError::InventoryMismatch);
    assert_eq!((conversions.get(), advances.get()), (0, 0));
    let display = error.to_string();
    assert!(display.contains("文件清单对象"));
    assert!(display.contains("不同"));

    assert!(DirectoryOutline::capture(&inventory, &session, input()).is_ok());
    assert_eq!((conversions.get(), advances.get()), (1, 1));
}

// @trace 6
/// `capture` 对未知文件、显式非 Rust 文件及尚未发布的文件报告原解析键（parse key）。
#[test]
fn test_rejects_outline_without_a_published_source() {
    let inventory = inventory([file(0, "a.rs", 0, None), file(0, "b.rs", 1, Some(false))]);
    let session = SourceSession::new(Arc::clone(&inventory), 128);
    for file_id in [0, 1, u64::MAX] {
        let original =
            Arc::new(SourceText::from_bytes(version(file_id, 0), b"mod a;".to_vec(), 128).unwrap());
        let outline = Arc::new(FileOutline::parse(original, RustEdition::Rust2021));
        let key = outline.key();
        let error = DirectoryOutline::capture(&inventory, &session, [outline])
            .err()
            .unwrap();
        assert_eq!(error, DirectoryOutlineError::NoPublishedSource { key });
        let display = error.to_string();
        assert!(display.contains("没有已发布源码"));
        assert!(display.contains(&format!("{key:?}")));
    }
}

// @trace 7
/// `capture` 以源码对象身份核对同源。
/// 同字节同解析键（parse key）的独立文本及旧版均报告最近发布的文件版本（file version）。
#[test]
fn test_rejects_different_source_identity_and_old_revisions() {
    let (inventory, mut session, _) = one_file();
    let first = version(0, 1);
    let original = session.submit(first, b"mod a;".to_vec()).unwrap();
    let separate = Arc::new(SourceText::from_bytes(first, b"mod a;".to_vec(), 128).unwrap());
    assert_eq!(separate.text(), original.text());
    assert!(!Arc::ptr_eq(&separate, &original));
    let different = Arc::new(FileOutline::parse(separate, RustEdition::Rust2021));
    let correct = Arc::new(FileOutline::parse(original, RustEdition::Rust2021));
    let key = different.key();
    assert_eq!(key, correct.key());

    assert_eq!(
        DirectoryOutline::capture(&inventory, &session, [different]).err(),
        Some(DirectoryOutlineError::SourceMismatch {
            key,
            published: first
        }),
    );
    let newer = version(0, 9);
    session.submit(newer, b"mod newer;".to_vec()).unwrap();
    session
        .mark_unavailable(version(0, 10), "更新内容暂不可读".to_owned())
        .unwrap();
    let error = DirectoryOutline::capture(&inventory, &session, [correct])
        .err()
        .unwrap();
    assert_eq!(
        error,
        DirectoryOutlineError::SourceMismatch {
            key,
            published: newer
        }
    );
    let display = error.to_string();
    assert!(display.contains("源码对象与已发布源码不同"));
    assert!(display.contains("解析键"));
    assert!(display.contains(&format!("{key:?}")));
    assert!(display.contains("已发布文件版本"));
    assert!(display.contains(&format!("{newer:?}")));
}

// @trace 8
/// `capture` 先检查源码再查重复解析键（parse key）。首个错误后停止读取，
/// 已暂存的单文件大纲（file outline）随本次构造释放。
#[test]
fn test_rejects_duplicate_and_stops_after_first_error() {
    let (inventory, mut session, file_path) = one_file();
    let file_version = version(0, 0);
    let source = session.submit(file_version, b"mod a;".to_vec()).unwrap();
    let unrelated =
        Arc::new(SourceText::from_bytes(file_version, b"mod a;".to_vec(), 128).unwrap());
    let valid = Arc::new(FileOutline::parse(source, RustEdition::Rust2021));
    let invalid = Arc::new(FileOutline::parse(unrelated, RustEdition::Rust2021));
    let key = valid.key();
    assert_eq!(invalid.key(), key);
    let holds = Arc::strong_count(&valid);
    for (items, expected) in [
        (
            [&valid, &valid, &invalid],
            DirectoryOutlineError::DuplicateOutline { key },
        ),
        (
            [&valid, &invalid, &valid],
            DirectoryOutlineError::SourceMismatch {
                key,
                published: file_version,
            },
        ),
    ] {
        let consumed = Cell::new(0);
        let input = items
            .into_iter()
            .cloned()
            .inspect(|_| consumed.set(consumed.get() + 1));
        let error = DirectoryOutline::capture(&inventory, &session, input)
            .err()
            .unwrap();
        assert_eq!(error, expected);
        assert_eq!(consumed.get(), 2);
        let display = error.to_string();
        assert!(display.contains(&format!("{key:?}")));
        if matches!(expected, DirectoryOutlineError::DuplicateOutline { .. }) {
            assert!(display.contains("解析键重复"));
        }
        assert_eq!(Arc::strong_count(&valid), holds);
    }
    let good = DirectoryOutline::capture(&inventory, &session, [Arc::clone(&valid)]).unwrap();
    let actual = good
        .node(&file_path)
        .unwrap()
        .file_outline(RustEdition::Rust2021)
        .unwrap();
    assert!(Arc::ptr_eq(actual, &valid));
}

// @trace 9
/// `capture` 接收第一份大纲，第二份因无发布源码失败。
/// 释放调用方的迭代器（iterator）时，第一份大纲的弱引用（weak reference）应已失效。
#[test]
fn test_releases_temporary_outlines_before_dropping_input() {
    /// 迭代器（iterator）移交强引用，释放时借弱引用（weak reference）观察共享对象是否仍存续。
    struct ObservedDrop<'a> {
        items: std::array::IntoIter<Arc<FileOutline>, 2>,
        first: Weak<FileOutline>,
        alive_on_drop: &'a Cell<Option<bool>>,
    }

    impl Iterator for ObservedDrop<'_> {
        type Item = Arc<FileOutline>;

        fn next(&mut self) -> Option<Self::Item> {
            self.items.next()
        }
    }

    impl Drop for ObservedDrop<'_> {
        fn drop(&mut self) {
            self.alive_on_drop.set(Some(self.first.upgrade().is_some()));
        }
    }

    let (inventory, mut session, _) = one_file();
    let source = session.submit(version(0, 0), b"mod a;".to_vec()).unwrap();
    let first = Arc::new(FileOutline::parse(source, RustEdition::Rust2021));
    let reference = Arc::downgrade(&first);
    let unknown = Arc::new(
        SourceText::from_bytes(version(u64::MAX, 0), b"mod unknown;".to_vec(), 128).unwrap(),
    );
    let second = Arc::new(FileOutline::parse(unknown, RustEdition::Rust2021));
    let key = second.key();
    let alive_on_drop = Cell::new(None);
    let input = ObservedDrop {
        items: [first, second].into_iter(),
        first: reference,
        alive_on_drop: &alive_on_drop,
    };
    let result = DirectoryOutline::capture(&inventory, &session, input);
    assert_eq!(
        result.err(),
        Some(DirectoryOutlineError::NoPublishedSource { key })
    );
    assert_eq!(alive_on_drop.get(), Some(false));
}
