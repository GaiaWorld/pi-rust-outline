//! 使用实际的两个文件版本验证语法、大纲和文本比较。

#![cfg(feature = "syntax")]

use std::num::NonZeroU32;
use std::sync::Arc;

use pi_rust_outline::diff::{
    ChangeField, ChangeKind, ConfigurationMismatch, DiffError, DiffInput, DiffLimit, DiffOptions,
    DiffStatus, ModulePathStep, ModuleSelection, OutlineDiff, OutlineMapping, OutlineSelection,
    SyntaxDiff, TextPatch,
};
use pi_rust_outline::inventory::{FileInventory, InventoryEntry, VirtualPath};
use pi_rust_outline::module_tree::{
    BuildContext, CfgSetting, ModuleBudget, ModuleSources, ModuleTree,
};
use pi_rust_outline::outline::{FileOutline, OutlineName, OutlineNode};
use pi_rust_outline::source::{FileVersion, SourceText};
use pi_rust_outline::submission::SourceSession;
use pi_rust_outline::syntax::{ParsedFile, RustEdition};

const EDITION: RustEdition = RustEdition::Rust2021;

// 使用固定的文件标识（file ID）与指定修订号（revision）创建完整原文。
fn source(revision: u64, text: &str) -> Arc<SourceText> {
    Arc::new(
        SourceText::from_bytes(
            FileVersion {
                file_id: 1,
                revision,
            },
            text.as_bytes().to_vec(),
            4096,
        )
        .unwrap(),
    )
}

// 创建包含快照编号和选定视图的比较端点（diff input）。
fn side<T>(snapshot: u64, view: T) -> DiffInput<T> {
    DiffInput { snapshot, view }
}

// 从实际的先序声明中选取唯一名称。
fn named<'a>(file: &'a FileOutline, expected: &str) -> OutlineNode<'a> {
    file.nodes()
        .find(|node| match node.name() {
            OutlineName::Named { text, .. } => text == expected,
            _ => false,
        })
        .unwrap()
}

// @trace 1
/// `TextPatch::between` 和 `apply` 在 UTF-8 字符边界重放精确文本编辑（text edit）。
#[test]
fn test_utf8_text_patch_uses_original_half_open_range() {
    let old = source(3, "秦 = 旧\r\n");
    let new = source(4, "泰 = 新\r\n");
    let patch = TextPatch::between(&old, &new);
    let edit = patch.edit().unwrap();
    assert_eq!(edit.delete.version(), old.version());
    assert_eq!(old.slice(edit.delete), Some("秦 = 旧"));
    assert_eq!(edit.replacement, "泰 = 新");
    assert_eq!(patch.apply(&old, 64).unwrap(), new.text());
    assert_eq!(
        patch.apply(&old, 1),
        Err(DiffError::TextLimit {
            bytes: new.text().len() as u32,
            limit: 1
        })
    );
    let foreign = source(3, old.text());
    assert_eq!(patch.apply(&foreign, 64), Err(DiffError::TextBase));
    let same = TextPatch::between(&old, &foreign);
    assert!(same.edit().is_none());
    assert_eq!(same.apply(&old, 64).unwrap(), old.text());
    let empty = source(5, "");
    assert_eq!(
        TextPatch::between(&empty, &new).apply(&empty, 64).unwrap(),
        new.text()
    );
    assert_eq!(
        TextPatch::between(&new, &empty).apply(&new, 64).unwrap(),
        ""
    );
}

// @trace 2
/// `SyntaxDiff::compare` 独立报告词元（token）变化并按选项跳过空白与注释（trivia）。
#[test]
fn test_syntax_diff_trivia_structure_and_boundaries() {
    let old = ParsedFile::parse(source(1, "fn f() { 22; }\n"), EDITION);
    let trivia = ParsedFile::parse(source(2, "// note\r\nfn f(){22;}\r\n"), EDITION);
    let stable = SyntaxDiff::compare(
        side(10, old.root()),
        side(11, trivia.root()),
        DiffOptions {
            trivia: false,
            ..DiffOptions::default()
        },
    );
    assert_eq!(stable.status(), DiffStatus::Complete);
    assert!(stable.changes().is_empty());
    let similar = SyntaxDiff::compare(
        side(10, old.root()),
        side(11, trivia.root()),
        DiffOptions::default(),
    );
    assert!(!similar.changes().is_empty());
    let after = ParsedFile::parse(source(3, "fn f() { 9; }\n"), EDITION);
    let before_fn = old
        .root()
        .children()
        .find(|node| node.kind_name() == "FN")
        .unwrap();
    let after_fn = after
        .root()
        .children()
        .find(|node| node.kind_name() == "FN")
        .unwrap();
    let changed = SyntaxDiff::compare(
        side(10, before_fn),
        side(12, after_fn),
        DiffOptions::default(),
    );
    assert_eq!(
        (changed.before().snapshot, changed.after().snapshot),
        (10, 12)
    );
    assert_eq!(changed.before().files[0].edition, EDITION);
    let step = &changed.changes()[0];
    assert_eq!(step.kind, ChangeKind::Changed);
    assert!(step.fields.contains(&ChangeField::Structure));
    assert_eq!(
        old.source()
            .slice(step.before.as_ref().unwrap().span.unwrap()),
        Some("22")
    );
    assert_eq!(
        after
            .source()
            .slice(step.after.as_ref().unwrap().span.unwrap()),
        Some("9")
    );
    let limited = SyntaxDiff::compare(
        side(10, old.root()),
        side(12, after.root()),
        DiffOptions {
            elements: 1,
            changes: 1,
            ..DiffOptions::default()
        },
    );
    assert_eq!(limited.status(), DiffStatus::Limited(DiffLimit::Elements));
    assert_eq!(limited.changes().len(), 1);
    assert_eq!(limited.changes()[0].kind, ChangeKind::Replaced);
}

// @trace 3
/// `OutlineDiff::compare` 使用明确映射（outline mapping）识别移动和改名。默认跳过普通函数体与注释。
#[test]
fn test_outline_fields_default_and_explicit_mapping() {
    let old = FileOutline::parse(
        source(
            1,
            "mod first { pub fn previous(x: u32) -> u32 {x} } mod second {}",
        ),
        EDITION,
    );
    let same = FileOutline::parse(
        source(
            2,
            "// extra\nmod first { pub fn previous(x:u32)->u32 {x + 1} } mod second {}",
        ),
        EDITION,
    );
    let unchanged = OutlineDiff::compare(
        side(1, OutlineSelection::File(&old)),
        side(2, OutlineSelection::File(&same)),
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    assert_eq!(unchanged.status(), DiffStatus::Complete);
    assert!(unchanged.changes().is_empty());
    let new = FileOutline::parse(
        source(
            3,
            "mod first {} mod second { pub fn renamed(x: u64) -> u32 {x as u32} }",
        ),
        EDITION,
    );
    let mapping = [OutlineMapping {
        before: named(&old, "previous"),
        after: named(&new, "renamed"),
        before_module: None,
        after_module: None,
    }];
    let changed = OutlineDiff::compare(
        side(1, OutlineSelection::File(&old)),
        side(3, OutlineSelection::File(&new)),
        DiffOptions::default(),
        &mapping,
    )
    .unwrap();
    let moved = changed
        .changes()
        .iter()
        .find(|change| change.kind == ChangeKind::Moved)
        .unwrap();
    assert_eq!(moved.before.as_ref().unwrap().name, Some("previous"));
    assert_eq!(moved.after.as_ref().unwrap().name, Some("renamed"));
    assert!(moved.fields.contains(&ChangeField::Name));
    assert!(moved.fields.contains(&ChangeField::Signature));
    assert!(moved.fields.contains(&ChangeField::Order));
    let foreign_file = FileOutline::parse(source(3, new.source().text()), EDITION);
    let wrong = [OutlineMapping {
        before: named(&old, "previous"),
        after: named(&foreign_file, "renamed"),
        before_module: None,
        after_module: None,
    }];
    assert_eq!(
        OutlineDiff::compare(
            side(1, OutlineSelection::File(&old)),
            side(3, OutlineSelection::File(&new)),
            DiffOptions::default(),
            &wrong
        )
        .err(),
        Some(DiffError::Mapping(0))
    );
}

// @trace 4
/// `OutlineDiff::compare` 将语法恢复（error recovery）和同名候选保留为待定。
#[test]
fn test_outline_recovery_and_duplicates_preserve_only_known_changes() {
    let old = FileOutline::parse(
        source(1, "pub fn kept(x: u32) {} pub fn later() {}"),
        EDITION,
    );
    let new = FileOutline::parse(source(2, "pub fn kept(x: u64) {} pub fn broken("), EDITION);
    assert!(!new.diagnostics().is_empty());
    let compared = OutlineDiff::compare(
        side(1, OutlineSelection::File(&old)),
        side(2, OutlineSelection::File(&new)),
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    assert_eq!(compared.status(), DiffStatus::Partial);
    assert!(compared
        .changes()
        .iter()
        .any(|change| change.kind == ChangeKind::Changed
            && change.before.as_ref().and_then(|entry| entry.name) == Some("kept")));
    assert!(compared
        .changes()
        .iter()
        .any(|change| change.kind == ChangeKind::Uncertain
            && change.before.as_ref().and_then(|entry| entry.name) == Some("later")));

    let old = FileOutline::parse(
        source(5, "fn visit(x: u32) {} fn visit(x: u64) {}"),
        EDITION,
    );
    let new = FileOutline::parse(
        source(6, "fn visit(x: u64) {} fn visit(x: u32) {}"),
        EDITION,
    );
    let unique = OutlineDiff::compare(
        side(5, OutlineSelection::File(&old)),
        side(6, OutlineSelection::File(&new)),
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    assert!(unique.changes().is_empty());
    let identical = FileOutline::parse(
        source(7, "fn visit(x: u64) {} fn visit(x: u64) {}"),
        EDITION,
    );
    let ambiguous = OutlineDiff::compare(
        side(5, OutlineSelection::File(&old)),
        side(7, OutlineSelection::File(&identical)),
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    assert_eq!(ambiguous.status(), DiffStatus::Partial);
    assert!(ambiguous
        .changes()
        .iter()
        .any(|change| change.kind == ChangeKind::Uncertain));
}

// @trace 5
/// `OutlineDiff::compare` 保留同一逻辑路径切换的定义及两端实际构建上下文（build context）。
#[test]
fn test_logical_module_diff_reports_path_and_configurations() {
    let root = VirtualPath::new(0, "src/lib.rs").unwrap();
    let entries = [
        (1, "src/lib.rs"),
        (2, "src/cache.rs"),
        (3, "src/cache_v2.rs"),
    ]
    .map(|(file_id, relative)| InventoryEntry::File {
        path: VirtualPath::new(0, relative).unwrap(),
        file_id,
        rust: None,
    });
    let inventory =
        Arc::new(FileInventory::new(entries, [VirtualPath::new(0, "").unwrap()]).unwrap());
    let mut session = SourceSession::new(Arc::clone(&inventory), 4096);
    for (id, text) in [
        (3, "pub struct Item;"),
        (2, "pub struct Item;"),
        (1, "pub mod cache;"),
    ] {
        session
            .submit(
                FileVersion {
                    file_id: id,
                    revision: 1,
                },
                text.as_bytes().to_vec(),
            )
            .unwrap();
    }
    let before = ModuleSources::capture(&inventory, &session, []).unwrap();
    session
        .submit(
            FileVersion {
                file_id: 1,
                revision: 2,
            },
            b"#[path=\"cache_v2.rs\"] pub mod cache;".to_vec(),
        )
        .unwrap();
    let after = ModuleSources::capture(&inventory, &session, []).unwrap();
    let context = BuildContext {
        crate_instance_id: 91,
        root: &root,
        edition: EDITION,
        target_triple: "x86_64-unknown-linux-gnu",
        compilation_mode: "library",
        cfg_source: "test",
        cfg_complete: true,
        cfg: &[],
        path_mappings: &[],
    };
    let budget = ModuleBudget {
        files: 8,
        nodes: NonZeroU32::new(8).unwrap(),
        candidates: 16,
    };
    let old = ModuleTree::build(&before, context, budget).unwrap();
    let new = ModuleTree::build(&after, context, budget).unwrap();
    let alt = ModuleTree::build(
        &after,
        BuildContext {
            target_triple: "wasm32-unknown-unknown",
            ..context
        },
        budget,
    )
    .unwrap();
    let path = [ModulePathStep {
        name: "cache",
        lexical_scope: None,
    }];
    let select = |tree| {
        OutlineSelection::Module(ModuleSelection {
            tree,
            target: "sample/lib",
            configuration: "default",
            path: &path,
            descendants: true,
            dependencies: None,
        })
    };
    let compared = OutlineDiff::compare(
        side(1, select(&old)),
        side(2, select(&new)),
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    let change = compared
        .changes()
        .iter()
        .find(|change| change.fields.contains(&ChangeField::Origin))
        .unwrap();
    assert_eq!(
        change.before.as_ref().unwrap().path.unwrap().relative(),
        "src/cache.rs"
    );
    assert_eq!(
        change.after.as_ref().unwrap().path.unwrap().relative(),
        "src/cache_v2.rs"
    );
    assert_eq!(
        change
            .after
            .as_ref()
            .unwrap()
            .definition
            .unwrap()
            .version()
            .file_id,
        3
    );
    assert_eq!(
        compared.before().context.unwrap().target_triple,
        context.target_triple
    );
    let mismatch = OutlineDiff::compare(
        side(1, select(&old)),
        side(2, select(&alt)),
        DiffOptions::default(),
        &[],
    )
    .err()
    .unwrap();
    match mismatch {
        DiffError::Configuration {
            mismatch: ConfigurationMismatch::Triple,
            scopes,
        } => {
            assert_eq!(
                scopes[0].module.unwrap().target_triple,
                context.target_triple
            );
            assert_eq!(scopes[1].module.unwrap().path, path);
        }
        other => panic!("意外的比较错误 {other}"),
    }
    let allowed = OutlineDiff::compare(
        side(1, select(&old)),
        side(2, select(&alt)),
        DiffOptions {
            different_configuration: true,
            ..DiffOptions::default()
        },
        &[],
    )
    .unwrap();
    assert_eq!(
        allowed.after().context.unwrap().target_triple,
        "wasm32-unknown-unknown"
    );
    let version = |revision| FileVersion {
        file_id: 1,
        revision,
    };
    let cfg = [CfgSetting {
        name: "first",
        value: None,
        enabled: true,
    }];
    let configured = BuildContext {
        cfg: &cfg,
        ..context
    };
    session
        .submit(
            version(3),
            concat!(
                "#[cfg(first)] #[path=\"cache.rs\"] pub mod cache; ",
                "#[cfg(not(first))] #[path=\"cache_v2.rs\"] pub mod cache;"
            )
            .as_bytes()
            .to_vec(),
        )
        .unwrap();
    let capture = ModuleSources::capture(&inventory, &session, []).unwrap();
    let old = ModuleTree::build(&capture, configured, budget).unwrap();
    let new = ModuleTree::build(&capture, context, budget).unwrap();
    for steps in [&path[..], &[][..]] {
        let request = |tree| {
            OutlineSelection::Module(ModuleSelection {
                tree,
                target: "sample/lib",
                configuration: "default",
                path: steps,
                descendants: true,
                dependencies: None,
            })
        };
        let diff = OutlineDiff::compare(
            side(4, request(&old)),
            side(5, request(&new)),
            DiffOptions::default(),
            &[],
        )
        .unwrap();
        assert_eq!(diff.status(), DiffStatus::Complete);
        assert!(diff.changes().iter().any(|change| {
            change.fields.contains(&ChangeField::Origin)
                && change
                    .before
                    .as_ref()
                    .and_then(|entry| entry.path)
                    .map(VirtualPath::relative)
                    == Some("src/cache.rs")
                && change
                    .after
                    .as_ref()
                    .and_then(|entry| entry.path)
                    .map(VirtualPath::relative)
                    == Some("src/cache_v2.rs")
        }));
    }

    session
        .submit(
            version(4),
            b"#[cfg(first)] mod cache { pub fn entry() {} }".to_vec(),
        )
        .unwrap();
    let capture = ModuleSources::capture(&inventory, &session, []).unwrap();
    let old = ModuleTree::build(&capture, configured, budget).unwrap();
    let new = ModuleTree::build(&capture, context, budget).unwrap();
    let full = |tree| {
        OutlineSelection::Module(ModuleSelection {
            tree,
            target: "sample/lib",
            configuration: "default",
            path: &[],
            descendants: true,
            dependencies: None,
        })
    };
    let diff = OutlineDiff::compare(
        side(6, full(&old)),
        side(7, full(&new)),
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    assert_eq!(diff.status(), DiffStatus::Partial);
    assert!(diff
        .changes()
        .iter()
        .all(|change| change.kind != ChangeKind::Removed));
    assert!(diff.changes().iter().any(|change| {
        change.kind == ChangeKind::Uncertain
            && change.before.as_ref().and_then(|entry| entry.name) == Some("entry")
    }));
}

// @trace 6
/// `OutlineDiff::compare` 按选项报告文档注释（doc comment）、初始化表达式和同级重排。
#[test]
fn test_outline_options_choose_documentation_initializers_and_order() {
    let before = FileOutline::parse(
        source(
            8,
            "/// 旧\npub const N: u32 = 1; fn first() {} fn second() {}",
        ),
        EDITION,
    );
    let after = FileOutline::parse(
        source(
            9,
            "/// 新\npub const N: u32 = 2; fn second() {} fn first() {}",
        ),
        EDITION,
    );
    let default = OutlineDiff::compare(
        side(8, OutlineSelection::File(&before)),
        side(9, OutlineSelection::File(&after)),
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    assert_eq!(default.status(), DiffStatus::Complete);
    assert!(default.changes().is_empty());
    let chosen = OutlineDiff::compare(
        side(8, OutlineSelection::File(&before)),
        side(9, OutlineSelection::File(&after)),
        DiffOptions {
            docs: true,
            initializers: true,
            order: true,
            ..DiffOptions::default()
        },
        &[],
    )
    .unwrap();
    let constant = chosen
        .changes()
        .iter()
        .find(|change| change.before.as_ref().and_then(|entry| entry.name) == Some("N"))
        .unwrap();
    assert!(constant.fields.contains(&ChangeField::Docs));
    assert!(constant.fields.contains(&ChangeField::Initializer));
    assert_eq!(
        before
            .source()
            .slice(constant.before.as_ref().unwrap().initializer.unwrap()),
        Some("1")
    );
    assert!(chosen
        .changes()
        .iter()
        .any(|change| change.kind == ChangeKind::Moved
            && change.fields.contains(&ChangeField::Order)));
}

// @trace 7
/// `OutlineDiff::compare` 在接收新版时将已发布的旧定义保留为可定位的待定变化（uncertain change）。
#[test]
fn test_pending_newer_publication_does_not_confirm_an_unchanged_module() {
    use pi_rust_outline::diff::UncertainReason;
    use pi_rust_outline::submission::FileContentStatus;

    let root = VirtualPath::new(0, "lib.rs").unwrap();
    let inventory = Arc::new(
        FileInventory::new(
            [InventoryEntry::File {
                path: root.clone(),
                file_id: 1,
                rust: None,
            }],
            [],
        )
        .unwrap(),
    );
    let mut session = SourceSession::new(Arc::clone(&inventory), 4096);
    session
        .submit(
            FileVersion {
                file_id: 1,
                revision: 1,
            },
            b"pub struct Old;".to_vec(),
        )
        .unwrap();
    let before = ModuleSources::capture(&inventory, &session, []).unwrap();
    let pending = FileVersion {
        file_id: 1,
        revision: 2,
    };
    session.begin(pending, Some(32)).unwrap();
    let after = ModuleSources::capture(&inventory, &session, []).unwrap();
    let context = BuildContext {
        crate_instance_id: 10,
        root: &root,
        edition: EDITION,
        target_triple: "x86_64-unknown-linux-gnu",
        compilation_mode: "library",
        cfg_source: "test",
        cfg_complete: true,
        cfg: &[],
        path_mappings: &[],
    };
    let budget = ModuleBudget {
        files: 16,
        nodes: NonZeroU32::new(16).unwrap(),
        candidates: 32,
    };
    let old = ModuleTree::build(&before, context, budget).unwrap();
    let new = ModuleTree::build(&after, context, budget).unwrap();
    assert_eq!(
        new.root()
            .definition()
            .unwrap()
            .outline
            .source()
            .version()
            .revision,
        1
    );
    let select = |tree| {
        OutlineSelection::Module(ModuleSelection {
            tree,
            target: "library",
            configuration: "default",
            path: &[],
            descendants: false,
            dependencies: None,
        })
    };
    let compared = OutlineDiff::compare(
        side(1, select(&old)),
        side(2, select(&new)),
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    assert_eq!(compared.status(), DiffStatus::Partial);
    let uncertain = compared
        .changes()
        .iter()
        .find(|change| {
            change
                .uncertainty
                .as_ref()
                .is_some_and(|reason| reason.reason == UncertainReason::Source)
        })
        .unwrap();
    assert!(matches!(uncertain.after.as_ref().unwrap().content,
        Some(FileContentStatus::Receiving { version, .. }) if version == pending));
    assert!(compared
        .changes()
        .iter()
        .all(|change| change.kind != ChangeKind::Removed));
}

// @trace 8
/// `OutlineDiff::compare` 在宏展开（macro expansion）内容互换时保留原调用和生成文件。
#[test]
fn test_expansion_changes_remain_bound_to_the_original_call() {
    use pi_rust_outline::dependencies::{
        CrateDependencies, DependencyFacts, ExpansionEvidence, ExpansionFragment, FileReferences,
        ReferenceKind,
    };

    let root = VirtualPath::new(0, "lib.rs").unwrap();
    let first_path = VirtualPath::new(0, "first.rs").unwrap();
    let second_path = VirtualPath::new(0, "second.rs").unwrap();
    let entries = [(1, &root), (2, &first_path), (3, &second_path)].map(|(file_id, path)| {
        InventoryEntry::File {
            path: path.clone(),
            file_id,
            rust: None,
        }
    });
    let inventory =
        Arc::new(FileInventory::new(entries, [VirtualPath::new(0, "").unwrap()]).unwrap());
    let mut session = SourceSession::new(Arc::clone(&inventory), 4096);
    let original = session
        .submit(
            FileVersion {
                file_id: 1,
                revision: 1,
            },
            b"include!(\"first.rs\");\ninclude!(\"second.rs\");".to_vec(),
        )
        .unwrap();
    let old_first = session
        .submit(
            FileVersion {
                file_id: 2,
                revision: 1,
            },
            b"const X: u8 = 1;".to_vec(),
        )
        .unwrap();
    let old_second = session
        .submit(
            FileVersion {
                file_id: 3,
                revision: 1,
            },
            b"const Y: u8 = 2;".to_vec(),
        )
        .unwrap();
    let before = ModuleSources::capture(&inventory, &session, []).unwrap();
    let new_first = session
        .submit(
            FileVersion {
                file_id: 2,
                revision: 2,
            },
            b"const Y: u8 = 2;".to_vec(),
        )
        .unwrap();
    let new_second = session
        .submit(
            FileVersion {
                file_id: 3,
                revision: 2,
            },
            b"const X: u8 = 1;".to_vec(),
        )
        .unwrap();
    let after = ModuleSources::capture(&inventory, &session, []).unwrap();
    let context = BuildContext {
        crate_instance_id: 7,
        root: &root,
        edition: EDITION,
        target_triple: "x86_64-unknown-linux-gnu",
        compilation_mode: "library",
        cfg_source: "test",
        cfg_complete: true,
        cfg: &[],
        path_mappings: &[],
    };
    let budget = ModuleBudget {
        files: 8,
        nodes: NonZeroU32::new(8).unwrap(),
        candidates: 16,
    };
    let old_tree = ModuleTree::build(&before, context, budget).unwrap();
    let new_tree = ModuleTree::build(&after, context, budget).unwrap();
    let references = FileReferences::from_syntax(&ParsedFile::parse(original, EDITION));
    let calls = references
        .references()
        .filter(|reference| {
            matches!(
                reference.kind(),
                ReferenceKind::MacroCall(ExpansionFragment::Items)
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), 2);

    // 将一个真实原调用关联到指定生成文件（generated file）的完整原文。
    fn evidence<'a>(
        module: pi_rust_outline::module_tree::ModuleNode<'a>,
        call: pi_rust_outline::dependencies::SourceReference<'a>,
        generated_path: &'a VirtualPath,
        generated_source: &'a SourceText,
    ) -> ExpansionEvidence<'a> {
        ExpansionEvidence {
            module,
            call,
            generated_path,
            generated_source,
            generated_span: generated_source
                .span(0, generated_source.text().len() as u32)
                .unwrap(),
            fragment: ExpansionFragment::Items,
            references: None,
            mappings: &[],
            origin: "test",
        }
    }
    let old_facts = [
        evidence(old_tree.root(), calls[0], &first_path, &old_first),
        evidence(old_tree.root(), calls[1], &second_path, &old_second),
    ];
    let new_facts = [
        evidence(new_tree.root(), calls[0], &first_path, &new_first),
        evidence(new_tree.root(), calls[1], &second_path, &new_second),
    ];
    let old_deps = CrateDependencies::capture(
        &old_tree,
        &[],
        [&references],
        DependencyFacts {
            expansions: &old_facts,
            ..DependencyFacts::default()
        },
    )
    .unwrap();
    let new_deps = CrateDependencies::capture(
        &new_tree,
        &[],
        [&references],
        DependencyFacts {
            expansions: &new_facts,
            ..DependencyFacts::default()
        },
    )
    .unwrap();
    let select = |tree, dependencies| {
        OutlineSelection::Module(ModuleSelection {
            tree,
            dependencies,
            target: "test/lib",
            configuration: "default",
            path: &[],
            descendants: true,
        })
    };
    let diff = OutlineDiff::compare(
        side(1, select(&old_tree, Some(&old_deps))),
        side(2, select(&new_tree, Some(&new_deps))),
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    let expansions = diff
        .changes()
        .iter()
        .filter(|change| {
            change
                .before
                .as_ref()
                .is_some_and(|entry| entry.expansion_call.is_some())
        })
        .collect::<Vec<_>>();
    assert_eq!(expansions.len(), 2);
    for change in expansions {
        let old = change.before.as_ref().unwrap();
        let new = change.after.as_ref().unwrap();
        assert_eq!(old.expansion_call, new.expansion_call);
        assert_eq!(old.path, new.path);
        assert!(change.fields.contains(&ChangeField::Signature));
    }

    let without_evidence = OutlineDiff::compare(
        side(1, select(&old_tree, Some(&old_deps))),
        side(2, select(&new_tree, None)),
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    assert_eq!(without_evidence.status(), DiffStatus::Partial);
    assert_eq!(
        without_evidence
            .changes()
            .iter()
            .filter(|change| {
                change.kind == ChangeKind::Uncertain
                    && change
                        .before
                        .as_ref()
                        .is_some_and(|entry| entry.expansion_call.is_some())
            })
            .count(),
        2
    );
}

// @trace 9
/// `OutlineDiff::compare` 在零预算（budget）下确认相同且完备的选区，并保留两端原文。
#[test]
fn test_same_complete_outline_needs_no_scan_and_keeps_both_sources() {
    let file = FileOutline::parse(source(16, "pub fn kept() {}"), EDITION);
    let diff = OutlineDiff::compare(
        side(1, OutlineSelection::Subtree(named(&file, "kept"))),
        side(2, OutlineSelection::Subtree(named(&file, "kept"))),
        DiffOptions {
            elements: 0,
            changes: 0,
            ..DiffOptions::default()
        },
        &[],
    )
    .unwrap();
    assert_eq!(diff.status(), DiffStatus::Complete);
    assert!(diff.changes().is_empty());
    assert!(std::ptr::eq(diff.before().files[0].source, file.source()));
    assert!(std::ptr::eq(diff.after().files[0].source, file.source()));
}

// @trace 10
/// `OutlineDiff::compare` 保持选区（selection）的半开边界及文件内声明顺序。
#[test]
fn test_subtree_excludes_later_diagnostics_and_output_orders_new_items() {
    let old = FileOutline::parse(source(1, "fn kept() {}"), EDITION);
    let new = FileOutline::parse(source(2, "fn kept() {}?"), EDITION);
    assert_eq!(new.diagnostics().len(), 1);
    assert_eq!(new.diagnostics()[0].span().unwrap().start_byte(), 12);
    let diff = OutlineDiff::compare(
        side(1, OutlineSelection::Subtree(named(&old, "kept"))),
        side(2, OutlineSelection::Subtree(named(&new, "kept"))),
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    assert_eq!(diff.status(), DiffStatus::Complete);
    assert!(diff.changes().is_empty());
    assert_eq!(diff.after().files[0].diagnostics.len(), 1);

    let first = FileOutline::parse(source(3, ""), EDITION);
    let second = FileOutline::parse(source(4, "fn z() {} fn a() {}"), EDITION);
    let diff = OutlineDiff::compare(
        side(3, OutlineSelection::File(&first)),
        side(4, OutlineSelection::File(&second)),
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    assert_eq!(diff.status(), DiffStatus::Complete);
    assert_eq!(
        diff.changes()
            .iter()
            .map(|change| change.after.as_ref().unwrap().name.unwrap())
            .collect::<Vec<_>>(),
        ["z", "a"]
    );
    let limited = OutlineDiff::compare(
        side(3, OutlineSelection::File(&first)),
        side(4, OutlineSelection::File(&second)),
        DiffOptions {
            changes: 1,
            ..DiffOptions::default()
        },
        &[],
    )
    .unwrap();
    assert_eq!(limited.status(), DiffStatus::Limited(DiffLimit::Changes));
    assert_eq!(limited.changes()[0].after.as_ref().unwrap().name, Some("z"));

    let old = FileOutline::parse(source(5, "fn kept(x: u8) {}"), EDITION);
    let new = FileOutline::parse(source(6, "fn kept(x: u64) { fn nested() {} }"), EDITION);
    let limited = OutlineDiff::compare(
        side(5, OutlineSelection::Subtree(named(&old, "kept"))),
        side(6, OutlineSelection::Subtree(named(&new, "kept"))),
        DiffOptions {
            elements: 20,
            ..DiffOptions::default()
        },
        &[],
    )
    .unwrap();
    assert_eq!(limited.status(), DiffStatus::Limited(DiffLimit::Elements));
    assert_eq!(limited.changes().len(), 1);
    assert_eq!(limited.changes()[0].fields, [ChangeField::Signature]);
}

// @trace 11
/// `OutlineDiff::compare` 从文件和内联模块读取各自的内层文档注释（inner doc comment）。
#[test]
fn test_file_and_module_docs_keep_their_original_owners() {
    let old = FileOutline::parse(
        source(
            1,
            "//! crate old\nmod inner { //! module old\nfn contained() {}\n}",
        ),
        EDITION,
    );
    let new = FileOutline::parse(
        source(
            2,
            "//! crate new\nmod inner { //! module new\nfn contained() {}\n}",
        ),
        EDITION,
    );
    let diff = OutlineDiff::compare(
        side(1, OutlineSelection::File(&old)),
        side(2, OutlineSelection::File(&new)),
        DiffOptions {
            docs: true,
            ..DiffOptions::default()
        },
        &[],
    )
    .unwrap();
    assert_eq!(diff.status(), DiffStatus::Complete);
    assert_eq!(diff.changes().len(), 2);
    let docs = diff
        .changes()
        .iter()
        .map(|change| {
            assert_eq!(change.fields, [ChangeField::Docs]);
            let subject = change.after.as_ref().unwrap();
            (subject.name, new.source().slice(subject.docs[0]).unwrap())
        })
        .collect::<Vec<_>>();
    assert_eq!(
        docs,
        [(None, "//! crate new"), (Some("inner"), "//! module new")]
    );
}
