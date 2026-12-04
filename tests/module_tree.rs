//! 经公开接口（API）验证共享目录捕获、逻辑模块树（logical module tree）及其源码定位。
//! 用例通过正常输入会话（input session）提交内存源码，各用例独立设置清单覆盖范围。
#![cfg(feature = "syntax")]

use std::num::NonZeroU32;
use std::ptr;
use std::sync::Arc;

use pi_rust_outline::directory::DirectoryOutlineError;
use pi_rust_outline::inventory::{FileInventory, InventoryEntry, InventoryLookup, VirtualPath};
use pi_rust_outline::module_tree::{
    BuildContext, CfgSetting, ModuleActivity, ModuleBudget, ModuleBuildError, ModuleLimit,
    ModuleNode, ModulePathMapping, ModuleResolution, ModuleSources, ModuleTree,
};
use pi_rust_outline::outline::{FileOutline, OutlineName};
use pi_rust_outline::source::{FileVersion, SourceText};
use pi_rust_outline::submission::{FileContentStatus, SourceSession};
use pi_rust_outline::syntax::RustEdition;

/// 在测试的默认虚拟根中构造合法的虚拟路径（virtual path）。
fn path(relative: &str) -> VirtualPath {
    VirtualPath::new(0, relative).unwrap()
}

/// 构造已登记的 Rust 文件。测试可用文件后缀推定类别。
fn file(relative: &str, file_id: u64) -> InventoryEntry {
    InventoryEntry::File {
        path: path(relative),
        file_id,
        rust: None,
    }
}

/// 使测试的会话（session）和捕获借用同一个清单对象。
fn session(
    entries: impl IntoIterator<Item = InventoryEntry>,
    complete: impl IntoIterator<Item = VirtualPath>,
) -> (Arc<FileInventory>, SourceSession) {
    let inventory = Arc::new(FileInventory::new(entries, complete).unwrap());
    let session = SourceSession::new(Arc::clone(&inventory), 4096);
    (inventory, session)
}

/// 用正常发布入口提交指定文件及修订号（revision）的 UTF-8 原文。
fn publish(
    session: &mut SourceSession,
    file_id: u64,
    revision: u64,
    text: &str,
) -> Arc<SourceText> {
    session
        .submit(FileVersion { file_id, revision }, text.as_bytes().to_vec())
        .unwrap()
}

/// 基本构建上下文（build context）采用调用方提供的库根和完整的空条件配置。
fn context(root: &VirtualPath) -> BuildContext<'_> {
    BuildContext {
        crate_instance_id: 1,
        root,
        edition: RustEdition::Rust2021,
        target_triple: "x86_64-unknown-linux-gnu",
        compilation_mode: "library",
        cfg_source: "测试声明",
        cfg_complete: true,
        cfg: &[],
        path_mappings: &[],
    }
}

/// 给普通构建留出足够预算，预算边界测试会单独设置各项上限。
fn budget() -> ModuleBudget {
    ModuleBudget {
        files: 32,
        nodes: NonZeroU32::new(64).unwrap(),
        candidates: 128,
    }
}

/// 读取遍历（traversal）中得到的逻辑名称，空字符串表示无名根或缺名条目。
fn names<'a>(nodes: impl Iterator<Item = ModuleNode<'a>>) -> Vec<&'a str> {
    nodes.map(|node| node.name().unwrap_or("")).collect()
}

/// 在使用唯一逻辑名称的用例中定位对应模块实例（module instance）。
fn module<'a>(tree: &'a ModuleTree<'_>, name: &str) -> ModuleNode<'a> {
    tree.nodes().find(|node| node.name() == Some(name)).unwrap()
}

// @trace 1
/// 同次捕获保留原大纲，输入会话（input session）释放后可用不同配置或库根构建。
#[test]
fn test_shared_capture_retains_original_outline_across_targets() {
    let root = path("src/lib.rs");
    let integration = path("tests/integration.rs");
    let (inventory, mut input) = session(
        [file(root.relative(), 1), file(integration.relative(), 2)],
        [path("")],
    );
    publish(&mut input, 2, 0, "#![cfg(enabled)]\nmod integration {}\n");
    let source = publish(&mut input, 1, 0, "#[cfg(enabled)] mod gated {}\n");
    let outline = Arc::new(FileOutline::parse(
        Arc::clone(&source),
        RustEdition::Rust2021,
    ));
    let captured = ModuleSources::capture(&inventory, &input, [Arc::clone(&outline)]).unwrap();
    publish(&mut input, 1, 1, "mod later {}\n");
    drop(input);

    let cfg = [CfgSetting {
        name: "enabled",
        value: None,
        enabled: true,
    }];
    let enabled = ModuleTree::build(
        &captured,
        BuildContext {
            cfg: &cfg,
            ..context(&root)
        },
        budget(),
    )
    .unwrap();
    let excluded = ModuleTree::build(&captured, context(&root), budget()).unwrap();
    let other = ModuleTree::build(
        &captured,
        BuildContext {
            crate_instance_id: 2,
            edition: RustEdition::Rust2024,
            cfg: &cfg,
            ..context(&integration)
        },
        budget(),
    )
    .unwrap();
    let original = captured.directory().node(&root).unwrap();
    assert!(Arc::ptr_eq(
        original.file_outline(RustEdition::Rust2021).unwrap(),
        &outline
    ));
    assert!(ptr::eq(
        enabled.root().definition().unwrap().outline,
        outline.as_ref()
    ));
    assert!(Arc::ptr_eq(
        enabled.root().content().unwrap().published.unwrap(),
        &source
    ));
    assert_eq!(module(&enabled, "gated").activity(), ModuleActivity::Active);
    assert_eq!(
        module(&excluded, "gated").activity(),
        ModuleActivity::Inactive
    );
    assert_eq!(names(other.nodes()), ["", "integration"]);
    assert_eq!(other.context().crate_instance_id, 2);
    assert_eq!(
        other.root().definition().unwrap().outline.key().edition,
        RustEdition::Rust2024
    );
    let disabled_root = ModuleTree::build(&captured, context(&integration), budget()).unwrap();
    assert_eq!(disabled_root.root().activity(), ModuleActivity::Inactive);
    assert_eq!(
        disabled_root.root().resolution(),
        ModuleResolution::Resolved
    );
    assert!(disabled_root.root().definition().is_some());
    assert!(disabled_root.root().children().next().is_none());
}

// @trace 2
/// 捕获沿用目录大纲（directory outline）的对象身份校验，连空清单也能区分来源。
#[test]
fn test_capture_rejects_foreign_inventory_and_source() {
    let (inventory, mut input) = session([file("src/lib.rs", 1)], []);
    let (foreign, _) = session([file("src/lib.rs", 1)], []);
    let source = publish(&mut input, 1, 0, "");
    let other = Arc::new(SourceText::from_bytes(source.version(), Vec::new(), 4096).unwrap());
    let outline = Arc::new(FileOutline::parse(other, RustEdition::Rust2021));
    assert!(matches!(
        ModuleSources::capture(&foreign, &input, []),
        Err(DirectoryOutlineError::InventoryMismatch)
    ));
    assert!(matches!(
        ModuleSources::capture(&inventory, &input, [outline]),
        Err(DirectoryOutlineError::SourceMismatch { .. })
    ));
    let (empty, input) = session([], []);
    let (foreign_empty, _) = session([], []);
    assert!(matches!(
        ModuleSources::capture(&foreign_empty, &input, []),
        Err(DirectoryOutlineError::InventoryMismatch)
    ));
    let capture = ModuleSources::capture(&empty, &input, []).unwrap();
    assert!(capture.directory().roots().next().is_none());
    let absent = path("absent.rs");
    let tree = ModuleTree::build(&capture, context(&absent), budget()).unwrap();
    assert_eq!(tree.root().resolution(), ModuleResolution::OutsideRoots);
}

// @trace 3
/// 先序（preorder）覆盖两种外置文件布局、内联模块及原始标识符（raw identifier）。
#[test]
fn test_layout_traversal_and_bidirectional_locations() {
    let files = [
        (
            "src/lib.rs",
            "mod inline { mod r#type; }\nmod foo;\nmod nest;\n",
        ),
        ("src/inline/type.rs", "pub fn run() {}\n"),
        ("src/foo.rs", "mod child;\n"),
        ("src/foo/child.rs", ""),
        ("src/nest/mod.rs", "mod leaf;\n"),
        ("src/nest/leaf.rs", ""),
    ];
    let (inventory, mut input) = session(
        files
            .iter()
            .enumerate()
            .map(|(index, (relative, _))| file(relative, index as u64)),
        [path("")],
    );
    for (index, (_, text)) in files.iter().enumerate().rev() {
        publish(&mut input, index as u64, 0, text);
    }
    let root = path("src/lib.rs");
    let captured = ModuleSources::capture(&inventory, &input, []).unwrap();
    let tree = ModuleTree::build(&captured, context(&root), budget()).unwrap();
    assert_eq!(
        names(tree.nodes()),
        ["", "inline", "type", "foo", "child", "nest", "leaf"]
    );
    assert_eq!(names(tree.root().children()), ["inline", "foo", "nest"]);
    assert_eq!(
        names(tree.root().descendants()),
        ["inline", "type", "foo", "child", "nest", "leaf"]
    );
    assert_eq!(names(tree.instances_for_file(0)), ["", "inline"]);
    assert!(tree.root().parent().is_none());
    assert!(tree.root().declaration().is_none());
    let root_definition = tree.root().definition().unwrap();
    assert_eq!(
        root_definition.outline.source().slice(root_definition.span),
        Some(files[0].1)
    );
    let inline = module(&tree, "inline");
    let inline_definition = inline.definition().unwrap();
    assert_eq!(
        inline_definition
            .outline
            .source()
            .slice(inline_definition.span),
        Some("{ mod r#type; }")
    );
    assert!(ptr::eq(inline_definition.outline, root_definition.outline));
    let raw = module(&tree, "type");
    assert!(matches!(
        raw.declaration().unwrap().name(),
        OutlineName::Named { text: "r#type", .. }
    ));
    assert_eq!(raw.parent().unwrap().name(), Some("inline"));
    assert_eq!(raw.definition().unwrap().path, &path("src/inline/type.rs"));
    assert_eq!(
        module(&tree, "child").definition().unwrap().path,
        &path("src/foo/child.rs")
    );
    assert_eq!(
        module(&tree, "leaf").definition().unwrap().path,
        &path("src/nest/leaf.rs")
    );
    let candidates = {
        let temporary = path("src/foo/mod.rs");
        tree.candidates_for_path(&temporary)
    };
    assert_eq!(names(candidates), ["foo"]);
    assert!(tree.limit_reached().is_none());

    let mut ordered = SourceSession::new(Arc::clone(&inventory), 4096);
    for (index, (_, text)) in files.iter().enumerate() {
        publish(&mut ordered, index as u64, 0, text);
    }
    let second = ModuleSources::capture(&inventory, &ordered, []).unwrap();
    let rebuilt = ModuleTree::build(&second, context(&root), budget()).unwrap();
    assert_eq!(names(rebuilt.nodes()), names(tree.nodes()));
    for (first, second) in tree.nodes().zip(rebuilt.nodes()) {
        assert_eq!(first.resolution(), second.resolution());
        assert_eq!(
            first.declaration().and_then(|node| node.span()),
            second.declaration().and_then(|node| node.span())
        );
        assert_eq!(
            first
                .definition()
                .map(|definition| (definition.path, definition.span)),
            second
                .definition()
                .map(|definition| (definition.path, definition.span)),
        );
    }
}

// @trace 4
/// 路径候选（path candidate）区分两处存在、尚未列齐、已确认缺失以及已选的非 Rust 文件。
#[test]
fn test_path_candidates_keep_inventory_evidence() {
    let root = path("src/lib.rs");
    let (inventory, mut input) = session(
        [
            file(root.relative(), 1),
            file("src/partial.rs", 2),
            file("src/clash.rs", 3),
            InventoryEntry::Directory {
                path: path("src/clash/mod.rs"),
            },
            InventoryEntry::Directory {
                path: path("src/reject.rs"),
            },
        ],
        [],
    );
    publish(
        &mut input,
        1,
        0,
        "mod partial; mod clash; mod missing; mod reject;",
    );
    publish(&mut input, 2, 0, "mod nested {}");
    let captured = ModuleSources::capture(&inventory, &input, []).unwrap();
    let tree = ModuleTree::build(&captured, context(&root), budget()).unwrap();
    let partial = module(&tree, "partial");
    let candidates = partial.candidates().collect::<Vec<_>>();
    assert_eq!(
        candidates
            .iter()
            .map(|candidate| candidate.requested)
            .collect::<Vec<_>>(),
        ["partial.rs", "partial/mod.rs"]
    );
    assert!(matches!(
        candidates[0].lookup,
        Some(InventoryLookup::Listed(_))
    ));
    assert_eq!(candidates[1].lookup, Some(InventoryLookup::Unknown));
    assert_eq!(partial.resolution(), ModuleResolution::WaitingForInventory);
    assert!(partial.definition().is_none());
    assert!(tree.instances_for_file(2).next().is_none());
    assert_eq!(
        module(&tree, "clash").resolution(),
        ModuleResolution::AmbiguousPath
    );
    assert_eq!(
        module(&tree, "reject").resolution(),
        ModuleResolution::WaitingForInventory
    );

    let entries = inventory.entries().cloned().collect::<Vec<_>>();
    let (inventory, mut input) = session(entries, [path("src")]);
    publish(
        &mut input,
        1,
        0,
        "mod partial; mod clash; mod missing; mod reject;",
    );
    publish(&mut input, 2, 0, "mod nested {}");
    let captured = ModuleSources::capture(&inventory, &input, []).unwrap();
    let tree = ModuleTree::build(&captured, context(&root), budget()).unwrap();
    assert_eq!(
        module(&tree, "missing").resolution(),
        ModuleResolution::Missing
    );
    assert_eq!(
        module(&tree, "reject").resolution(),
        ModuleResolution::NotRustSource
    );
    assert_eq!(
        module(&tree, "clash").resolution(),
        ModuleResolution::AmbiguousPath
    );
    assert_eq!(names(tree.instances_for_file(2)), ["partial", "nested"]);
    assert_eq!(
        names(tree.candidates_for_path(&path("src/missing.rs"))),
        ["missing"]
    );
}

// @trace 5
/// 路径已选时，读到的最新文件内容状态（file content status）与最近成功源码独立。
#[test]
fn test_waiting_failed_and_still_readable_file_content() {
    let root = path("src/lib.rs");
    let (inventory, mut input) = session(
        [
            file(root.relative(), 1),
            file("src/wait.rs", 2),
            file("src/fail.rs", 3),
            file("src/stale.rs", 4),
        ],
        [path("")],
    );
    publish(&mut input, 1, 0, "mod wait; mod fail; mod stale;");
    let waiting = FileVersion {
        file_id: 2,
        revision: 0,
    };
    input.begin(waiting, None).unwrap();
    let failed = FileVersion {
        file_id: 3,
        revision: 0,
    };
    assert!(input.submit(failed, vec![0xff]).is_err());
    let source = publish(&mut input, 4, 0, "mod retained {}");
    input
        .mark_unavailable(
            FileVersion {
                file_id: 4,
                revision: 1,
            },
            "新版本不可用".to_owned(),
        )
        .unwrap();
    let captured = ModuleSources::capture(&inventory, &input, []).unwrap();
    let tree = ModuleTree::build(&captured, context(&root), budget()).unwrap();
    assert_eq!(
        module(&tree, "wait").resolution(),
        ModuleResolution::WaitingForSource
    );
    assert!(
        matches!(module(&tree, "wait").content().unwrap().latest, FileContentStatus::Receiving { version, .. } if version == waiting)
    );
    assert_eq!(names(tree.instances_for_file(2)), ["wait"]);
    assert_eq!(
        module(&tree, "fail").resolution(),
        ModuleResolution::SourceUnavailable
    );
    assert!(
        matches!(module(&tree, "fail").content().unwrap().latest, FileContentStatus::InvalidUtf8 { version, valid_up_to: 0, .. } if version == failed)
    );
    let stale = module(&tree, "stale");
    assert_eq!(stale.resolution(), ModuleResolution::Resolved);
    assert!(matches!(
        stale.content().unwrap().latest,
        FileContentStatus::Unavailable {
            reason: "新版本不可用",
            ..
        }
    ));
    assert!(Arc::ptr_eq(
        stale.content().unwrap().published.unwrap(),
        &source
    ));
    assert_eq!(stale.definition().unwrap().span.version(), source.version());
    assert_eq!(names(stale.children()), ["retained"]);
}

// @trace 6
/// 条件编译（conditional compilation）保留三种真假结论，顺序读取首个生效路径。
#[test]
fn test_cfg_and_nested_cfg_attr_choose_only_proven_branches() {
    let root = path("src/lib.rs");
    let (inventory, mut input) = session(
        [
            file(root.relative(), 1),
            file("src/chosen.rs", 2),
            file("src/inner.rs", 3),
        ],
        [path("")],
    );
    let text = r#"
        #[cfg(all(unknown, off))] mod excluded;
        #[cfg(any(unknown, yes))] mod enabled {}
        #[cfg_attr(unknown, cfg(true))] mod unaffected {}
        #[cfg(all())] mod all_empty {}
        #[cfg(any())] mod any_empty;
        #[cfg(not(false))] mod negated {}
        #[cfg_attr(yes, cfg_attr(yes, path = "chosen.rs"))]
        #[path] mod chosen;
        #[cfg_attr(unknown, path = "chosen.rs")] mod undecided;
        mod inner;
        #[path] #[path = "chosen.rs"] mod invalid;
    "#;
    publish(&mut input, 1, 0, text);
    publish(&mut input, 2, 0, "mod found {}");
    publish(&mut input, 3, 0, "#![cfg(off)]\nmod not_read;");
    let cfg = [
        CfgSetting {
            name: "off",
            value: None,
            enabled: false,
        },
        CfgSetting {
            name: "yes",
            value: None,
            enabled: true,
        },
    ];
    let sources = ModuleSources::capture(&inventory, &input, []).unwrap();
    let tree = ModuleTree::build(
        &sources,
        BuildContext {
            cfg_complete: false,
            cfg: &cfg,
            ..context(&root)
        },
        budget(),
    )
    .unwrap();
    let excluded = module(&tree, "excluded");
    assert_eq!(excluded.activity(), ModuleActivity::Inactive);
    assert_eq!(excluded.resolution(), ModuleResolution::NotEvaluated);
    assert!(excluded.candidates().next().is_none());
    assert_eq!(
        module(&tree, "any_empty").activity(),
        ModuleActivity::Inactive
    );
    assert_eq!(
        module(&tree, "all_empty").activity(),
        ModuleActivity::Active
    );
    for name in ["enabled", "negated", "unaffected", "chosen"] {
        assert_eq!(
            module(&tree, name).activity(),
            ModuleActivity::Active,
            "{name}"
        );
    }
    assert_eq!(names(module(&tree, "chosen").children()), ["found"]);
    let undecided = module(&tree, "undecided");
    assert_eq!(undecided.activity(), ModuleActivity::Pending);
    assert_eq!(undecided.resolution(), ModuleResolution::NotEvaluated);
    let requests = undecided
        .candidates()
        .map(|candidate| candidate.requested)
        .collect::<Vec<_>>();
    assert_eq!(requests, ["chosen.rs", "undecided.rs", "undecided/mod.rs"]);
    assert!(undecided.definition().is_none());
    let inner = module(&tree, "inner");
    assert_eq!(inner.activity(), ModuleActivity::Inactive);
    assert_eq!(inner.resolution(), ModuleResolution::Resolved);
    assert!(inner.children().next().is_none());
    assert!(inner.definition().is_some());
    let ModuleResolution::InvalidAttribute { span } = module(&tree, "invalid").resolution() else {
        panic!("第一处路径属性必须报告原位置");
    };
    assert_eq!(
        tree.root()
            .definition()
            .unwrap()
            .outline
            .source()
            .slice(span),
        Some("#[path]")
    );
}

// @trace 7
/// 宿主（host）可映射跨根与宿主特有路径，同一目标上的两种默认请求仍冲突。
#[test]
fn test_explicit_cross_root_mappings_and_candidate_deduplication() {
    let root = path("src/lib.rs");
    let mapped = VirtualPath::new(7, "data/real.rs").unwrap();
    let nested = VirtualPath::new(7, "data/leaf.rs").unwrap();
    let outside = VirtualPath::new(8, "file.rs").unwrap();
    let base = path("src");
    let (inventory, mut input) = session(
        [
            file(root.relative(), 1),
            InventoryEntry::File {
                path: mapped.clone(),
                file_id: 2,
                rust: None,
            },
            InventoryEntry::File {
                path: nested.clone(),
                file_id: 3,
                rust: None,
            },
        ],
        [path(""), VirtualPath::new(7, "").unwrap()],
    );
    publish(
        &mut input,
        1,
        0,
        r#"
        #[path = r"C:\host\chosen.rs"] mod external;
        #[path = "../unknown.rs"] mod needs;
        #[path = "outside"] mod out;
        #[path = "outside"] mod out_inline { mod unused {} }
        #[path = "mapped-dir"] mod in_inline { mod inline_child; }
        #[path = "nul\0.rs"] mod invalid;
        mod clash;
    "#,
    );
    publish(&mut input, 2, 0, "mod leaf;");
    publish(&mut input, 3, 0, "");
    let mapped_dir = VirtualPath::new(7, "data").unwrap();
    let mappings = [
        ModulePathMapping {
            base: &base,
            requested: r"C:\host\chosen.rs",
            path: &mapped,
        },
        ModulePathMapping {
            base: &base,
            requested: "outside",
            path: &outside,
        },
        ModulePathMapping {
            base: &base,
            requested: "mapped-dir",
            path: &mapped_dir,
        },
        ModulePathMapping {
            base: &mapped_dir,
            requested: "inline_child.rs",
            path: &nested,
        },
        ModulePathMapping {
            base: &base,
            requested: "clash.rs",
            path: &mapped,
        },
        ModulePathMapping {
            base: &base,
            requested: "clash/mod.rs",
            path: &mapped,
        },
    ];
    let sources = ModuleSources::capture(&inventory, &input, []).unwrap();
    let tree = ModuleTree::build(
        &sources,
        BuildContext {
            path_mappings: &mappings,
            ..context(&root)
        },
        budget(),
    )
    .unwrap();
    assert_eq!(
        module(&tree, "external").definition().unwrap().path,
        &mapped
    );
    assert_eq!(module(&tree, "leaf").definition().unwrap().path, &nested);
    let needs = module(&tree, "needs");
    assert_eq!(needs.resolution(), ModuleResolution::NeedsPathMapping);
    let request = needs.candidates().next().unwrap();
    assert_eq!(request.requested, "../unknown.rs");
    assert!(request.lookup.is_none() && request.path.is_none());
    assert_eq!(
        module(&tree, "out").resolution(),
        ModuleResolution::OutsideRoots
    );
    let out_inline = module(&tree, "out_inline");
    assert_eq!(out_inline.resolution(), ModuleResolution::OutsideRoots);
    assert!(out_inline.definition().is_some());
    assert!(out_inline.children().next().is_none());
    let in_inline = module(&tree, "in_inline");
    assert_eq!(in_inline.resolution(), ModuleResolution::Resolved);
    assert_eq!(
        in_inline.candidates().next().unwrap().path,
        Some(&mapped_dir)
    );
    let inline_child = in_inline.children().next().unwrap();
    assert_eq!(inline_child.name(), module(&tree, "inline_child").name());
    assert_eq!(inline_child.definition().unwrap().path, &nested);
    assert_eq!(
        module(&tree, "invalid").resolution(),
        ModuleResolution::InvalidPath
    );
    assert_eq!(
        module(&tree, "clash").resolution(),
        ModuleResolution::AmbiguousPath
    );
    assert_eq!(
        names(tree.candidates_for_path(&mapped)),
        ["external", "clash"]
    );
}

// @trace 8
/// 块作用域（block scope）、语法恢复（error recovery）与 NFC（Normalization Form C）分别保留证据。
#[test]
fn test_lexical_containers_recovery_and_original_names() {
    let root = path("src/lib.rs");
    let (inventory, mut input) = session(
        [
            file(root.relative(), 1),
            file("src/Café/child.rs", 2),
            file("src/ok.rs", 3),
        ],
        [path("")],
    );
    let text = "fn one() { mod same {} mod bad; #[path = \"ok.rs\"] mod allowed; }\n\
                fn two() { mod same {} mod nested { mod denied; } }\n\
                { mod recovered; }\n\
                mod Cafe\u{301} { mod child; }\n\
                mod café;\n\
                trait Example { mod permitted {} fn method() { mod method_scope {} } }\n\
                mod permitted { mod intact {} }\n\
                mod dup {} mod dup { mod unexpanded {} }\n";
    publish(&mut input, 1, 0, text);
    publish(&mut input, 2, 0, "");
    publish(&mut input, 3, 0, "");
    let sources = ModuleSources::capture(&inventory, &input, []).unwrap();
    let tree = ModuleTree::build(&sources, context(&root), budget()).unwrap();
    let same = tree
        .nodes()
        .filter(|node| node.name() == Some("same"))
        .collect::<Vec<_>>();
    assert_eq!(same.len(), 2);
    assert!(same
        .iter()
        .all(|node| node.resolution() == ModuleResolution::Resolved));
    assert_ne!(
        same[0].lexical_scope().unwrap(),
        same[1].lexical_scope().unwrap()
    );
    assert_eq!(
        module(&tree, "bad").resolution(),
        ModuleResolution::InvalidPath
    );
    assert_eq!(
        module(&tree, "denied").resolution(),
        ModuleResolution::InvalidPath
    );
    assert!(module(&tree, "allowed").definition().is_some());
    let recovered = module(&tree, "recovered");
    assert_eq!(recovered.resolution(), ModuleResolution::IncompleteSyntax);
    let outline = tree.root().definition().unwrap().outline;
    assert_eq!(
        outline.source().slice(recovered.lexical_scope().unwrap()),
        Some("{ mod recovered; }")
    );
    assert!(recovered.declaration().is_some());
    assert!(!outline.diagnostics().is_empty());
    assert!(matches!(
        module(&tree, "Café").declaration().unwrap().name(),
        OutlineName::Named {
            text: "Cafe\u{301}",
            ..
        }
    ));
    assert_eq!(
        module(&tree, "child").definition().unwrap().path,
        &path("src/Café/child.rs")
    );
    assert_eq!(
        module(&tree, "café").resolution(),
        ModuleResolution::InvalidPath
    );
    let legal = tree
        .nodes()
        .filter(|node| node.name() == Some("permitted"))
        .collect::<Vec<_>>();
    assert_eq!(legal.len(), 2);
    assert_eq!(legal[0].resolution(), ModuleResolution::IncompleteSyntax);
    assert!(legal[0].declaration().is_some());
    assert_eq!(names(legal[1].children()), ["intact"]);
    assert_eq!(
        module(&tree, "method_scope").resolution(),
        ModuleResolution::Resolved
    );
    let duplicates = tree
        .nodes()
        .filter(|node| node.name() == Some("dup"))
        .collect::<Vec<_>>();
    assert_eq!(duplicates.len(), 2);
    for duplicate in duplicates {
        assert_eq!(duplicate.resolution(), ModuleResolution::DuplicateName);
        assert!(duplicate.definition().is_some());
        assert!(duplicate.children().next().is_none());
    }
}

// @trace 9
/// 循环（cycle）受当前活跃祖先链约束，同一解析键（parse key）的兄弟复用不占额外文件预算。
#[test]
fn test_cycles_only_cut_ancestor_edges_and_reuse_sibling_files() {
    let root = path("src/lib.rs");
    let (inventory, mut input) = session(
        [file(root.relative(), 1), file("src/shared.rs", 2)],
        [path("")],
    );
    publish(
        &mut input,
        1,
        0,
        r#"#[path = "shared.rs"] mod left; #[path = "shared.rs"] mod right;"#,
    );
    publish(
        &mut input,
        2,
        0,
        r#"#[path = "lib.rs"] mod back; mod separate {} mod back { mod hidden {} }"#,
    );
    let sources = ModuleSources::capture(&inventory, &input, []).unwrap();
    let tree = ModuleTree::build(
        &sources,
        context(&root),
        ModuleBudget {
            files: 2,
            ..budget()
        },
    )
    .unwrap();
    assert!(tree.limit_reached().is_none());
    assert_eq!(
        names(tree.nodes()),
        ["", "left", "back", "separate", "back", "right", "back", "separate", "back"]
    );
    let left = module(&tree, "left");
    let right = module(&tree, "right");
    assert!(ptr::eq(
        left.definition().unwrap().outline,
        right.definition().unwrap().outline
    ));
    for parent in [left, right] {
        let duplicate = parent
            .children()
            .filter(|node| node.name() == Some("back"))
            .collect::<Vec<_>>();
        assert_eq!(duplicate[0].resolution(), ModuleResolution::Cycle);
        assert_eq!(duplicate[1].resolution(), ModuleResolution::DuplicateName);
        for node in duplicate {
            assert!(node.content().is_some());
            assert!(node.children().next().is_none());
        }
    }
}

// @trace 10
/// 对照三类模块构建预算（module build budget）的精确停止位置及部分结果的查询范围。
#[test]
fn test_budget_keeps_root_and_defers_unchecked_siblings() {
    let root = path("src/lib.rs");
    let (inventory, mut input) = session([file(root.relative(), 1)], [path("")]);
    let source = publish(
        &mut input,
        1,
        0,
        "mod same { mod hidden {} }\nmod same {}\nmod absent;\n",
    );
    let sources = ModuleSources::capture(&inventory, &input, []).unwrap();
    let base = context(&root);
    let nodes = ModuleTree::build(
        &sources,
        base,
        ModuleBudget {
            nodes: NonZeroU32::new(2).unwrap(),
            ..budget()
        },
    )
    .unwrap();
    let Some(ModuleLimit::Nodes { at: Some(at) }) = nodes.limit_reached() else {
        panic!("节点预算应记录首个未纳入的声明");
    };
    assert_eq!(source.slice(at), Some("mod same {}"));
    assert_eq!(names(nodes.nodes()), ["", "same"]);
    assert_eq!(
        nodes.root().children().next().unwrap().resolution(),
        ModuleResolution::LimitReached
    );
    assert!(nodes
        .root()
        .children()
        .next()
        .unwrap()
        .children()
        .next()
        .is_none());
    assert_eq!(names(nodes.instances_for_file(1)), ["", "same"]);
    let files = ModuleTree::build(
        &sources,
        base,
        ModuleBudget {
            files: 0,
            ..budget()
        },
    )
    .unwrap();
    assert_eq!(files.limit_reached(), Some(ModuleLimit::Files { at: None }));
    assert_eq!(files.root().resolution(), ModuleResolution::LimitReached);
    let candidates = ModuleTree::build(
        &sources,
        base,
        ModuleBudget {
            candidates: 0,
            ..budget()
        },
    )
    .unwrap();
    assert_eq!(
        candidates.limit_reached(),
        Some(ModuleLimit::Candidates { at: None })
    );
    assert_eq!(names(candidates.nodes()), [""]);
    let one_short = ModuleTree::build(
        &sources,
        base,
        ModuleBudget {
            candidates: 2,
            ..budget()
        },
    )
    .unwrap();
    let Some(ModuleLimit::Candidates { at: Some(at) }) = one_short.limit_reached() else {
        panic!("第二个默认候选应触发候选预算");
    };
    assert_eq!(source.slice(at), Some("mod absent;"));
    assert_eq!(
        names(one_short.candidates_for_path(&path("src/absent.rs"))),
        ["absent"]
    );
    let exact = ModuleTree::build(
        &sources,
        base,
        ModuleBudget {
            files: 1,
            candidates: 3,
            nodes: NonZeroU32::new(4).unwrap(),
        },
    )
    .unwrap();
    assert!(exact.limit_reached().is_none());
    assert_eq!(names(exact.nodes()), ["", "same", "same", "absent"]);
    assert_eq!(
        module(&exact, "absent").resolution(),
        ModuleResolution::Missing
    );
}

// @trace 11
/// 按根、条件配置项（configuration option）和模块路径映射（module path mapping）的次序返回首个输入错误。
#[test]
fn test_invalid_input_precedes_tree_construction() {
    let root = path("src/lib.rs");
    let dir = path("src");
    let empty = path("");
    let other = path("src/other.rs");
    let (inventory, input) = session([file(root.relative(), 1)], []);
    let sources = ModuleSources::capture(&inventory, &input, []).unwrap();
    let valid = CfgSetting {
        name: "feature",
        value: Some("one"),
        enabled: true,
    };
    let cfg = [
        valid,
        valid,
        CfgSetting {
            enabled: false,
            ..valid
        },
    ];
    let valid_map = ModulePathMapping {
        base: &dir,
        requested: "selected",
        path: &root,
    };
    let bad_map = ModulePathMapping {
        requested: "x\0y",
        ..valid_map
    };
    let mapping = [
        valid_map,
        valid_map,
        ModulePathMapping {
            path: &other,
            ..valid_map
        },
    ];
    let first = ModuleTree::build(
        &sources,
        BuildContext {
            cfg: &cfg,
            path_mappings: &[bad_map],
            ..context(&empty)
        },
        budget(),
    )
    .err();
    assert_eq!(first.unwrap(), ModuleBuildError::InvalidRoot);
    let second = ModuleTree::build(
        &sources,
        BuildContext {
            cfg: &cfg,
            path_mappings: &[bad_map],
            ..context(&root)
        },
        budget(),
    )
    .err();
    assert_eq!(
        second.unwrap(),
        ModuleBuildError::ConflictingCfg {
            first: 0,
            second: 2
        }
    );
    let third = ModuleTree::build(
        &sources,
        BuildContext {
            cfg: &[
                valid,
                CfgSetting {
                    name: "bad name",
                    ..valid
                },
            ],
            path_mappings: &mapping,
            ..context(&root)
        },
        budget(),
    )
    .err();
    assert_eq!(third.unwrap(), ModuleBuildError::InvalidCfg { index: 1 });
    let fourth = ModuleTree::build(
        &sources,
        BuildContext {
            cfg: &[
                valid,
                CfgSetting {
                    value: Some("two"),
                    enabled: false,
                    ..valid
                },
            ],
            path_mappings: &mapping,
            ..context(&root)
        },
        budget(),
    )
    .err();
    let conflict = fourth.unwrap();
    assert_eq!(
        conflict,
        ModuleBuildError::ConflictingPathMapping {
            first: 0,
            second: 2
        }
    );
    assert!(conflict.to_string().contains('2'));
    let fifth = ModuleTree::build(
        &sources,
        BuildContext {
            path_mappings: &[valid_map, bad_map],
            ..context(&root)
        },
        budget(),
    )
    .err();
    assert_eq!(
        fifth.unwrap(),
        ModuleBuildError::InvalidPathMapping { index: 1 }
    );
}

// @trace 12
/// 检查控制属性（attribute）的实际 Rust 字符串格式和内外条件组合。
#[test]
fn test_rejects_literal_suffixes_and_proves_inline_inactivity() {
    let root = path("src/lib.rs");
    let (inventory, mut input) = session(
        [file(root.relative(), 1), file("src/works.rs", 2)],
        [path("")],
    );
    let source = publish(
        &mut input,
        1,
        0,
        r#"
        #[path = "works.rs"bad] mod bad_path;
        #[cfg(feature = "yes"bad)] mod bad_cfg {}
        #[path = "works\x2\
          ers"] mod invalid_split_escape;
        #[cfg(no_evidence)] mod inactive { #![cfg(false)] mod unreachable; }
    "#,
    );
    publish(&mut input, 2, 0, "");
    let capture = ModuleSources::capture(&inventory, &input, []).unwrap();
    let cfg = [CfgSetting {
        name: "feature",
        value: Some("yes"),
        enabled: true,
    }];
    let tree = ModuleTree::build(
        &capture,
        BuildContext {
            cfg_complete: false,
            cfg: &cfg,
            ..context(&root)
        },
        budget(),
    )
    .unwrap();
    for (name, expected) in [
        ("bad_path", r#"#[path = "works.rs"bad]"#),
        ("bad_cfg", r#"#[cfg(feature = "yes"bad)]"#),
        (
            "invalid_split_escape",
            "#[path = \"works\\x2\\\n          ers\"]",
        ),
    ] {
        let node = module(&tree, name);
        let ModuleResolution::InvalidAttribute { span } = node.resolution() else {
            panic!("带无效后缀的控制属性必须保留原文位置");
        };
        assert_eq!(source.slice(span), Some(expected));
        assert!(node.candidates().next().is_none());
    }
    let inactive = module(&tree, "inactive");
    assert_eq!(inactive.activity(), ModuleActivity::Inactive);
    assert_eq!(inactive.resolution(), ModuleResolution::Resolved);
    assert!(inactive.definition().is_some());
    assert!(inactive.children().next().is_none());
}

// @trace 13
/// 属性恢复、原始标识符（raw identifier）和续行的判据来自固定 Rust 编译器（rustc）。
#[test]
fn test_control_attributes_follow_rust_grammar_and_line_endings() {
    let root = path("src/lib.rs");
    let (inventory, mut input) = session(
        [file(root.relative(), 1), file("src/works.rs", 2)],
        [path("")],
    );
    let source = publish(
        &mut input,
        1,
        0,
        concat!(
            "#[path = \"works.rs\"\nmod missing_bracket;\n",
            "#[cfg(all(yes yes))] mod missing_comma {}\n",
            "#[r#cfg(r#all(yes))] mod raw_name {}\n",
            "#[r#cfg_attr(yes, r#cfg_attr(yes, path = \"works.rs\"))] mod raw_attr;\n",
            "#[cfg(feature = r\"line\r\nvalue\")] mod raw_crlf {}\n",
            "#[cfg(feature = \"line\r\nvalue\")] mod ordinary_crlf {}\n",
            "#[cfg(feature = \"line\\r\\nvalue\")] mod escaped {}\n",
            "#[path = \"wor\\\r\n   ks.rs\"] mod continua;\n",
            "#[path = \"works.rs\\\n   \"] mod terminal_continuation;\n",
            "#[path = \"wor\\\n\n    ks.rs\"] mod multiple_continuations;\n",
            "#[path = \"works\\\n \r.rs\"] mod cr_continuation;\n",
            "#[cfg(any(yes, r#self))] mod invalid_raw_cfg {}\n",
            "#[unsafe(cfg(false))] mod unsafe_cfg {}\n",
            "#[unsafe(path = \"works.rs\")] mod unsafe_path;\n",
            "mod r#self { mod misleading {} }\n",
        ),
    );
    publish(&mut input, 2, 0, "");
    let capture = ModuleSources::capture(&inventory, &input, []).unwrap();
    let cfg = [
        CfgSetting {
            name: "yes",
            value: None,
            enabled: true,
        },
        CfgSetting {
            name: "feature",
            value: Some("line\nvalue"),
            enabled: true,
        },
    ];
    let tree = ModuleTree::build(
        &capture,
        BuildContext {
            cfg: &cfg,
            ..context(&root)
        },
        budget(),
    )
    .unwrap();
    for name in [
        "missing_bracket",
        "missing_comma",
        "invalid_raw_cfg",
        "unsafe_cfg",
        "unsafe_path",
    ] {
        let ModuleResolution::InvalidAttribute { span } = module(&tree, name).resolution() else {
            panic!("{name} 必须给出无效属性的位置");
        };
        assert!(source.slice(span).unwrap().starts_with("#["));
    }
    let malformed = module(&tree, "self");
    assert_eq!(malformed.resolution(), ModuleResolution::IncompleteSyntax);
    assert!(malformed.children().next().is_none());
    for name in ["raw_name", "raw_crlf", "ordinary_crlf"] {
        assert_eq!(
            module(&tree, name).activity(),
            ModuleActivity::Active,
            "{name}"
        );
    }
    assert_eq!(
        module(&tree, "escaped").activity(),
        ModuleActivity::Inactive
    );
    for name in [
        "raw_attr",
        "continua",
        "terminal_continuation",
        "multiple_continuations",
        "cr_continuation",
    ] {
        let node = module(&tree, name);
        assert_eq!(node.resolution(), ModuleResolution::Resolved, "{name}");
        assert_eq!(node.definition().unwrap().path, &path("src/works.rs"));
    }
}
