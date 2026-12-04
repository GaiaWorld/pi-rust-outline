//! 通过独立视图验证同次捕获、共享持有、预算和分页（pagination）。

#![cfg(feature = "syntax")]

use std::cell::Cell;
use std::num::{NonZeroU32, NonZeroUsize};
use std::sync::Arc;

use pi_rust_outline::comments::CommentIndex;
use pi_rust_outline::directory::DirectoryOutlineError;
use pi_rust_outline::inventory::{FileInventory, InventoryEntry, VirtualPath};
use pi_rust_outline::module_tree::{BuildContext, ModuleBudget};
use pi_rust_outline::outline::{FileOutline, OutlineLinkError, OutlineName};
use pi_rust_outline::source::FileVersion;
use pi_rust_outline::submission::SourceSession;
use pi_rust_outline::syntax::{ParsedFile, RustEdition};
use pi_rust_outline::views::{
    syntax_walk, CacheBudget, CacheStatus, CacheUse, PageStatus, Pages, RetainedViews, ViewError,
    ViewRequest, ViewSnapshot,
};

const EDITION: RustEdition = RustEdition::Rust2021;

// 固定虚拟根，便于独立比较文件位置。
fn path(relative: &str) -> VirtualPath {
    VirtualPath::new(0, relative).unwrap()
}

// 所有用例通过同一结构登记存在及未发布的文件。
fn inventory() -> Arc<FileInventory> {
    Arc::new(
        FileInventory::new(
            [
                (1, "lib.rs"),
                (2, "next.rs"),
                (3, "unavailable.rs"),
                (4, "more.rs"),
            ]
            .map(|(file_id, relative)| InventoryEntry::File {
                path: path(relative),
                file_id,
                rust: None,
            }),
            [path("")],
        )
        .unwrap(),
    )
}

// 用真实会话入口发布指定版本的原文。
fn put(input: &mut SourceSession, file_id: u64, revision: u64, text: &str) -> FileVersion {
    let version = FileVersion { file_id, revision };
    input.submit(version, text.as_bytes().to_vec()).unwrap();
    version
}

// 明确每项请求的 Rust 版本（edition）。
fn want(file_id: u64, views: RetainedViews) -> ViewRequest {
    ViewRequest {
        file_id,
        edition: EDITION,
        views,
    }
}

// 普通用例用足够预算，资源上限由专门用例验证。
fn ample() -> CacheBudget {
    CacheBudget {
        files: 20,
        source_bytes: 4096,
    }
}

// @trace 1
/// 两类视图分别可以缓存或独立重建。按大纲条目定位时校验原对象。
#[test]
fn test_independent_views_details_and_comments_share_published_text() {
    let inventory = inventory();
    let mut session = SourceSession::new(Arc::clone(&inventory), 4096);
    let text = "/// 说明\nfn main() { let _ = ; }\nmod next;";
    put(&mut session, 1, 3, text);
    put(&mut session, 2, 3, "pub struct Content;");
    let requests = [
        want(1, RetainedViews::Both),
        want(2, RetainedViews::Outline),
    ];
    let snap = ViewSnapshot::capture(31, &inventory, &session, None, &requests, ample()).unwrap();
    assert_eq!(snap.id(), 31);
    assert_eq!(
        snap.cache()[0].status,
        CacheStatus::Retained {
            syntax: Some(CacheUse::Built),
            outline: Some(CacheUse::Built)
        }
    );
    assert_eq!(
        snap.cache()[1].status,
        CacheStatus::Retained {
            syntax: None,
            outline: Some(CacheUse::Built)
        }
    );
    let parsed = snap.syntax(1, EDITION, 0).unwrap();
    let outline = snap.outline(1, EDITION, 0).unwrap();
    assert!(std::ptr::eq(parsed.source(), outline.source()));
    assert!(!parsed.diagnostics().is_empty());
    assert_eq!(parsed.diagnostics().len(), outline.diagnostics().len());
    let item = outline
        .nodes()
        .find(|node| matches!(node.name(), OutlineName::Named { text: "main", .. }))
        .unwrap();
    let detail = snap.details(&item, 0).unwrap();
    assert!(std::ptr::eq(detail.parsed(), parsed.as_ref()));
    assert_eq!(detail.node().unwrap().kind_name(), "FN");
    let comments = CommentIndex::from_syntax(&parsed);
    let from_outline = CommentIndex::from_outline(&outline);
    assert_eq!(
        comments
            .comments()
            .map(|comment| comment.raw())
            .collect::<Vec<_>>(),
        from_outline
            .comments()
            .map(|comment| comment.raw())
            .collect::<Vec<_>>(),
    );
    assert!(matches!(
        snap.syntax(2, EDITION, 0),
        Err(ViewError::ByteLimit {
            bytes: 19,
            limit: 0
        })
    ));
    let requested = snap.syntax(2, EDITION, 19).unwrap();
    assert!(std::ptr::eq(
        requested.source(),
        snap.outline(2, EDITION, 0).unwrap().source()
    ));
    let source = session.content(1).unwrap().published.unwrap();
    let wrong_rules = FileOutline::parse(Arc::clone(source), RustEdition::Rust2015);
    assert!(matches!(
        snap.details(&wrong_rules.nodes().next().unwrap(), 0),
        Err(ViewError::ByteLimit { .. })
    ));
    let recreated = Arc::new(
        pi_rust_outline::source::SourceText::from_bytes(
            source.version(),
            text.as_bytes().to_vec(),
            4096,
        )
        .unwrap(),
    );
    let foreign = FileOutline::parse(recreated, EDITION);
    assert!(matches!(
        snap.details(&foreign.nodes().next().unwrap(), 0),
        Err(ViewError::Link(OutlineLinkError::SourceMismatch))
    ));
}

// @trace 2
/// 新版重建改动的文件，同时保留其它文件真实视图对象及旧读取结果。
#[test]
fn test_new_snapshot_reuses_unchanged_views_and_keeps_previous_snapshot_valid() {
    let inventory = inventory();
    let mut session = SourceSession::new(Arc::clone(&inventory), 4096);
    let first = put(&mut session, 1, 1, "mod next; pub struct Before;");
    put(&mut session, 2, 1, "fn stable() {}");
    let wanted = [want(1, RetainedViews::Both), want(2, RetainedViews::Both)];
    let old = ViewSnapshot::capture(1, &inventory, &session, None, &wanted, ample()).unwrap();
    let old_parsed = old.syntax(1, EDITION, 0).unwrap();
    let old_stable = old.syntax(2, EDITION, 0).unwrap();
    let old_stable_outline = old.outline(2, EDITION, 0).unwrap();
    let second = put(&mut session, 1, 2, "mod next; pub struct After;");
    let new = ViewSnapshot::capture(2, &inventory, &session, Some(&old), &wanted, ample()).unwrap();
    assert_eq!(
        new.cache()[0].status,
        CacheStatus::Retained {
            syntax: Some(CacheUse::Built),
            outline: Some(CacheUse::Built)
        }
    );
    assert_eq!(
        new.cache()[1].status,
        CacheStatus::Retained {
            syntax: Some(CacheUse::Reused),
            outline: Some(CacheUse::Reused)
        }
    );
    assert!(Arc::ptr_eq(
        &old_stable,
        &new.syntax(2, EDITION, 0).unwrap()
    ));
    assert!(Arc::ptr_eq(
        &old_stable_outline,
        &new.outline(2, EDITION, 0).unwrap()
    ));
    let stale_item = old.outline(1, EDITION, 0).unwrap();
    assert!(
        matches!(new.details(&stale_item.nodes().next().unwrap(), 0),
        Err(ViewError::Link(OutlineLinkError::ParseKeyMismatch { expected, actual }))
        if expected.version == first && actual.version == second)
    );
    assert_eq!(old_parsed.source().version(), first);
    assert_eq!(
        new.syntax(1, EDITION, 0).unwrap().source().version(),
        second
    );
    assert_eq!(
        new.details(&old_stable_outline.nodes().next().unwrap(), 0)
            .unwrap()
            .node()
            .unwrap()
            .kind_name(),
        "FN"
    );
    drop(session);
    drop(old);
    let root = path("lib.rs");
    let module_tree = new
        .modules(
            BuildContext {
                crate_instance_id: 8,
                root: &root,
                edition: EDITION,
                target_triple: "x86_64-unknown-linux-gnu",
                compilation_mode: "library",
                cfg_source: "test",
                cfg_complete: true,
                cfg: &[],
                path_mappings: &[],
            },
            ModuleBudget {
                files: 8,
                nodes: NonZeroU32::new(8).unwrap(),
                candidates: 16,
            },
        )
        .unwrap();
    let child = module_tree
        .root()
        .children()
        .next()
        .unwrap()
        .definition()
        .unwrap();
    assert!(std::ptr::eq(child.outline, old_stable_outline.as_ref()));
}

// @trace 3
/// 缓存停止后保留目录。输入重复和不同会话对象均有明确错误。
#[test]
fn test_cache_reports_budget_and_missing_without_inventing_files() {
    let inventory = inventory();
    let mut session = SourceSession::new(Arc::clone(&inventory), 4096);
    put(&mut session, 1, 0, "mod next;");
    put(&mut session, 2, 0, "fn several() {}");
    put(&mut session, 4, 0, "");
    let wanted = [
        want(3, RetainedViews::Syntax),
        want(1, RetainedViews::Syntax),
        want(2, RetainedViews::Outline),
        want(4, RetainedViews::Both),
    ];
    let one = CacheBudget {
        files: 4,
        source_bytes: 9,
    };
    let snap = ViewSnapshot::capture(2, &inventory, &session, None, &wanted, one).unwrap();
    assert_eq!(
        snap.cache()
            .iter()
            .map(|entry| entry.status)
            .collect::<Vec<_>>(),
        [
            CacheStatus::Unavailable,
            CacheStatus::Retained {
                syntax: Some(CacheUse::Built),
                outline: None
            },
            CacheStatus::Budget,
            CacheStatus::Budget,
        ]
    );
    assert!(matches!(
        snap.syntax(3, EDITION, 0),
        Err(ViewError::SourceUnavailable(3))
    ));
    assert!(matches!(
        snap.syntax(100, EDITION, 0),
        Err(ViewError::File(100))
    ));
    assert!(snap.directory().node(&path("next.rs")).is_some());
    assert!(snap
        .outline(2, EDITION, 32)
        .unwrap()
        .nodes()
        .next()
        .is_some());
    assert!(snap
        .outline(4, EDITION, 0)
        .unwrap()
        .nodes()
        .next()
        .is_none());
    let by_count = ViewSnapshot::capture(
        3,
        &inventory,
        &session,
        None,
        &wanted,
        CacheBudget {
            files: 1,
            source_bytes: u64::MAX,
        },
    )
    .unwrap();
    assert_eq!(by_count.cache(), snap.cache());
    let duplicated = [
        wanted[1],
        ViewRequest {
            views: RetainedViews::Outline,
            ..wanted[1]
        },
    ];
    assert!(matches!(
        ViewSnapshot::capture(3, &inventory, &session, None, &duplicated, one),
        Err(ViewError::DuplicateRequest {
            first: 0,
            second: 1
        })
    ));
    let other = self::inventory();
    assert!(matches!(
        ViewSnapshot::capture(3, &other, &session, None, &[], one),
        Err(ViewError::Capture(DirectoryOutlineError::InventoryMismatch))
    ));
}

// @trace 4
/// 遍历从真实选区根开始。分页跳过触及未处理元素并可在停止后恢复。
#[test]
fn test_walk_pages_remain_in_original_selection_and_do_not_read_ahead() {
    let inventory = inventory();
    let mut session = SourceSession::new(Arc::clone(&inventory), 4096);
    let original = "fn inner() { let _ = 5; }";
    put(&mut session, 1, 0, original);
    let parsed = ParsedFile::parse(
        Arc::clone(session.content(1).unwrap().published.unwrap()),
        EDITION,
    );
    let root = parsed.root();
    let token = syntax_walk(parsed.root())
        .find(|(_, element)| element.is_token())
        .unwrap()
        .1;
    let original_token = token.span();
    let token_walk = syntax_walk(token).collect::<Vec<_>>();
    assert_eq!(token_walk.len(), 1);
    assert_eq!(token_walk[0].0, 0);
    assert!(token_walk[0].1.is_token());
    assert_eq!(token_walk[0].1.span(), original_token);
    let depths: Vec<_> = syntax_walk(parsed.root())
        .map(|(depth, element)| (depth, element.kind_name()))
        .collect();
    assert!(depths
        .iter()
        .any(|(depth, kind)| *depth == 4 && kind == "LET_STMT"));
    let function = root
        .children()
        .find(|element| element.kind_name() == "FN")
        .unwrap();
    let mut pages = Pages::new(syntax_walk(function));
    let first = pages.next_page(NonZeroUsize::new(2).unwrap(), None);
    assert_eq!(first.status, PageStatus::Full);
    assert_eq!(first.items[0].0, 0);
    assert_eq!(first.items[0].1.kind_name(), "FN");
    let mut calls = 0;
    let mut stop = || {
        calls += 1;
        true
    };
    let stopped = pages.next_page(NonZeroUsize::new(32).unwrap(), Some(&mut stop));
    assert_eq!(stopped.status, PageStatus::Cancelled);
    assert!(stopped.items.is_empty());
    assert_eq!(calls, 1);
    let last = pages.next_page(NonZeroUsize::new(64).unwrap(), None);
    assert_eq!(last.status, PageStatus::Complete);
    assert!(!last.items.is_empty());
    let reconstructed: String = first
        .items
        .into_iter()
        .chain(last.items)
        .filter(|(_, element)| element.is_token())
        .map(|(_, element)| parsed.source().slice(element.span().unwrap()).unwrap())
        .collect();
    assert_eq!(reconstructed, original);

    let read_count = Cell::new(0);
    let mut input = [1, 2].into_iter();
    let input = std::iter::from_fn(|| {
        read_count.set(read_count.get() + 1);
        input.next()
    });
    let mut pages = Pages::new(input);
    assert_eq!(
        pages.next_page(NonZeroUsize::new(1).unwrap(), None).items,
        [1]
    );
    assert_eq!(read_count.get(), 1);
    let stopped = pages.next_page(NonZeroUsize::new(1).unwrap(), Some(&mut || true));
    assert_eq!(stopped.status, PageStatus::Cancelled);
    assert_eq!(read_count.get(), 1);
    assert_eq!(
        pages.next_page(NonZeroUsize::new(1).unwrap(), None).items,
        [2]
    );
    assert_eq!(read_count.get(), 2);
    assert_eq!(
        pages
            .next_page(NonZeroUsize::new(1).unwrap(), Some(&mut || true))
            .status,
        PageStatus::Cancelled
    );
    assert_eq!(read_count.get(), 2);
    assert_eq!(
        pages.next_page(NonZeroUsize::new(1).unwrap(), None).status,
        PageStatus::Complete
    );
    assert_eq!(read_count.get(), 3);
    assert_eq!(
        pages
            .next_page(
                NonZeroUsize::new(1).unwrap(),
                Some(&mut || panic!("完成后不应调用"))
            )
            .status,
        PageStatus::Complete
    );
    assert_eq!(read_count.get(), 3);

    let mut pages = Pages::new(10..13);
    let mut checks = 0;
    let partial = pages.next_page(
        NonZeroUsize::new(3).unwrap(),
        Some(&mut || {
            checks += 1;
            checks == 2
        }),
    );
    assert_eq!(partial.status, PageStatus::Cancelled);
    assert_eq!(partial.items, [10]);
    assert_eq!(
        pages.next_page(NonZeroUsize::new(8).unwrap(), None).items,
        [11, 12]
    );
}
