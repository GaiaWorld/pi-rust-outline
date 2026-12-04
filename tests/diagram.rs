//! 从实际语法、大纲及逻辑模块入口验证字符图（text diagram）。

#![cfg(feature = "syntax")]

use std::num::NonZeroU32;
use std::sync::Arc;

use pi_rust_outline::dependencies::{
    CrateDependencies, DependencyEvidence, DependencyFacts, ExternalCrate, FileReferences,
    ReferenceBinding,
};
use pi_rust_outline::diagram::{
    DiagramDetail, DiagramError, DiagramLimit, DiagramOptions, DiagramRoot, DiagramStyle,
    TextDiagram,
};
use pi_rust_outline::inventory::{FileInventory, InventoryEntry, VirtualPath};
use pi_rust_outline::module_tree::{BuildContext, ModuleBudget, ModuleSources, ModuleTree};
use pi_rust_outline::outline::FileOutline;
use pi_rust_outline::source::{FileVersion, SourceText};
use pi_rust_outline::submission::SourceSession;
use pi_rust_outline::syntax::{ParsedFile, RustEdition};
use pi_rust_outline::views::syntax_walk;

const EDITION: RustEdition = RustEdition::Rust2021;

// 用固定文件版本（file version）接纳测试原文字节。
fn input(text: &str) -> Arc<SourceText> {
    Arc::new(
        SourceText::from_bytes(
            FileVersion {
                file_id: 1,
                revision: 0,
            },
            text.as_bytes().to_vec(),
            8192,
        )
        .unwrap(),
    )
}

// 选择可显示原文和诊断（diagnostic）的完整细节。
fn full() -> DiagramOptions {
    DiagramOptions {
        detail: DiagramDetail::Full,
        ..DiagramOptions::default()
    }
}

// @trace 1
/// TextDiagram::syntax 接受多个不相邻子树和明确的单个词元（token）。
#[test]
fn test_syntax_sections_escape_labels_and_respect_detail() {
    let parsed = ParsedFile::parse(
        input("fn 左() { let _ = \"甲\u{202e}乙\"; } fn middle() {} fn 右() {}"),
        EDITION,
    );
    let picked = || {
        let root = parsed.root();
        let mut children = root.children().filter(|node| node.kind_name() == "FN");
        [
            DiagramRoot::Subtree(children.next().unwrap()),
            DiagramRoot::Subtree(children.nth(1).unwrap()),
        ]
    };
    let ascii = TextDiagram::syntax(
        picked(),
        DiagramOptions {
            style: DiagramStyle::Ascii,
            ..full()
        },
    );
    assert_eq!(ascii.limit(), None);
    assert!(ascii.text().is_ascii());
    for escaped in ["\\u{5de6}", "\\u{53f3}", "\\u{7532}", "\\u{202e}"] {
        assert!(ascii.text().contains(escaped), "{escaped}");
    }
    assert!(!ascii.text().contains("middle"));
    assert_eq!(ascii.rows() as usize, ascii.text().lines().count());
    assert!(ascii.text().ends_with('\n'));
    let utf8 = TextDiagram::syntax(picked(), full());
    assert!(utf8.text().contains('左'));
    assert!(utf8.text().contains('右'));
    assert!(utf8.text().contains('甲'));
    assert!(!utf8.text().contains('\u{202e}'));
    assert!(utf8.text().contains("\\u{202e}"));
    let major = TextDiagram::syntax(picked(), DiagramOptions::default());
    assert!(!major.text().contains("IDENT"));
    assert!(!major.text().contains('@'));
    let token = syntax_walk(parsed.root())
        .find_map(|(_, element)| {
            (element.is_token()
                && element.span().and_then(|span| parsed.source().slice(span)) == Some("左"))
            .then_some(element)
        })
        .unwrap();
    let single = TextDiagram::syntax([DiagramRoot::Node(token)], DiagramOptions::default());
    assert_eq!(single.text(), "IDENT\n");
}

// @trace 2
/// TextDiagram::outline 和 file_outline 维持选区边界并分离已读诊断（diagnostic）。
#[test]
fn test_outline_selection_and_diagnostics_stay_in_their_scope() {
    let raw = "mod visible { fn nested() {} } fn kept() {} ?";
    let outline = FileOutline::parse(input(raw), EDITION);
    assert_eq!(outline.diagnostics().len(), 1);
    let only = TextDiagram::outline([DiagramRoot::Node(outline.roots().next().unwrap())], full());
    assert_eq!(only.rows(), 1);
    assert!(only.text().contains("visible"));
    assert!(!only.text().contains("nested"));
    assert!(!only.text().contains("diagnostic "));
    let selected = TextDiagram::outline(
        [DiagramRoot::Subtree(outline.roots().next().unwrap())],
        full(),
    );
    assert!(selected.text().contains("nested"));
    assert!(!selected.text().contains("diagnostic "));
    let complete = TextDiagram::file_outline(&outline, full());
    assert!(complete.text().contains("diagnostic "));
    assert!(complete.text().contains("kept"));
    assert!(complete.text().contains('@'));
    assert_eq!(
        complete.text(),
        TextDiagram::file_outline(&outline, full()).into_text()
    );

    let parsed = ParsedFile::parse(input(raw), EDITION);
    let root = parsed.root();
    let module = root
        .children()
        .find(|node| node.kind_name() == "MODULE")
        .unwrap();
    assert!(!TextDiagram::syntax([DiagramRoot::Subtree(module)], full())
        .text()
        .contains("diagnostic "));
    let whole = TextDiagram::syntax([DiagramRoot::Subtree(parsed.root())], full());
    assert!(whole.text().contains("diagnostic "));
}

// @trace 3
/// TextDiagram::syntax 的停止原因区分恰好用完、行回退和深度剪枝。
#[test]
fn test_budget_boundaries_keep_only_complete_lines_and_shallow_siblings() {
    let parsed = ParsedFile::parse(input("mod branch { fn nested() {} } fn kept() {}"), EDITION);
    let exact = DiagramOptions {
        max_depth: 0,
        max_elements: 1,
        max_rows: 1,
        max_bytes: 12,
        ..DiagramOptions::default()
    };
    let render = |options| TextDiagram::syntax([DiagramRoot::Node(parsed.root())], options);
    let diagram = render(exact);
    assert_eq!(diagram.text(), "SOURCE_FILE\n");
    assert_eq!(diagram.limit(), None);
    let no_bytes = render(DiagramOptions {
        max_bytes: 11,
        ..exact
    });
    assert_eq!(no_bytes.limit(), Some(DiagramLimit::Bytes));
    assert_eq!(no_bytes.text(), "");
    assert_eq!(no_bytes.rows(), 0);
    assert_eq!(
        render(DiagramOptions {
            max_rows: 0,
            max_bytes: 0,
            ..exact
        })
        .limit(),
        Some(DiagramLimit::Rows)
    );
    let zero = DiagramOptions {
        max_elements: 0,
        max_rows: 0,
        max_bytes: 0,
        ..exact
    };
    assert_eq!(render(zero).limit(), Some(DiagramLimit::Elements));
    assert_eq!(TextDiagram::syntax([], zero).limit(), None);

    let pruned = TextDiagram::syntax(
        [DiagramRoot::Subtree(parsed.root())],
        DiagramOptions {
            max_depth: 1,
            ..DiagramOptions::default()
        },
    );
    assert_eq!(pruned.limit(), Some(DiagramLimit::Depth));
    assert!(pruned.text().contains("MODULE"));
    assert!(pruned.text().contains("FN"));
    assert_eq!(pruned.rows(), 3);
}

// @trace 4
/// TextDiagram::directory 和 modules 读取同次目录、实际外置路径及已核外部库。
#[test]
fn test_directory_and_module_diagrams_keep_real_paths_and_dependency_identity() {
    let root = VirtualPath::new(21, "src/lib.rs").unwrap();
    let codec_path = VirtualPath::new(21, "src/codec.rs").unwrap();
    let inventory = Arc::new(
        FileInventory::new(
            [(1, &root), (2, &codec_path)].map(|(file_id, path)| InventoryEntry::File {
                path: path.clone(),
                file_id,
                rust: None,
            }),
            [VirtualPath::new(21, "").unwrap()],
        )
        .unwrap(),
    );
    let mut session = SourceSession::new(Arc::clone(&inventory), 8192);
    session
        .submit(
            FileVersion {
                file_id: 1,
                revision: 1,
            },
            b"fn leading() {} pub mod codec; fn center() {} pub mod missing;".to_vec(),
        )
        .unwrap();
    let codec = session
        .submit(
            FileVersion {
                file_id: 2,
                revision: 1,
            },
            b"use pkg::Type; pub fn run() {}".to_vec(),
        )
        .unwrap();
    let outline = Arc::new(FileOutline::parse(codec, EDITION));
    let sources = ModuleSources::capture(&inventory, &session, [Arc::clone(&outline)]).unwrap();
    let context = BuildContext {
        crate_instance_id: 1,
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
        files: 4,
        nodes: NonZeroU32::new(8).unwrap(),
        candidates: 12,
    };
    let tree = ModuleTree::build(&sources, context, budget).unwrap();
    let twin = ModuleTree::build(&sources, context, budget).unwrap();
    let module = tree
        .root()
        .children()
        .find(|node| node.name() == Some("codec"))
        .unwrap();
    let index = FileReferences::from_outline(&outline);
    let reference = index.references().next().unwrap();
    let bindings = [DependencyEvidence {
        module,
        reference,
        expansion: None,
        binding: ReferenceBinding::External(ExternalCrate::Package("pkg-id")),
        origin: "test",
    }];
    let dependencies = CrateDependencies::capture(
        &tree,
        &[],
        [&index],
        DependencyFacts {
            bindings: &bindings,
            ..DependencyFacts::default()
        },
    )
    .unwrap();

    let dir = TextDiagram::directory(
        [DiagramRoot::Subtree(
            sources
                .directory()
                .node(&VirtualPath::new(21, "src").unwrap())
                .unwrap(),
        )],
        EDITION,
        full(),
    );
    assert!(dir.text().contains("codec.rs"));
    assert!(dir.text().contains("run"));
    assert!(dir
        .text()
        .lines()
        .any(|line| line.contains("file src/codec.rs")
            && line.contains("[root 21]")
            && line.contains("@2:1:0..")));
    let graph = TextDiagram::modules(
        &tree,
        [DiagramRoot::Subtree(tree.root())],
        Some(&dependencies),
        full(),
    )
    .unwrap();
    assert_eq!(graph.limit(), None);
    assert!(graph.text().contains("-> src/codec.rs") || graph.text().contains("→ src/codec.rs"));
    assert!(graph.text().contains("missing"));
    assert!(graph.text().contains("Missing"));
    assert!(graph.text().contains("pkg-id"));
    assert!(graph.text().contains("pub mod codec"));
    let order = ["fn leading", "mod codec", "fn center", "mod missing"]
        .map(|label| graph.text().find(label).unwrap());
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(graph
        .text()
        .lines()
        .any(|line| line.contains("src/codec.rs") && line.contains("[root 21]")));
    assert!(graph.text().contains("run"));

    assert_eq!(
        TextDiagram::modules(&twin, [], Some(&dependencies), DiagramOptions::default()).err(),
        Some(DiagramError::Dependencies),
    );
    assert_eq!(
        TextDiagram::modules(
            &tree,
            [DiagramRoot::Node(twin.root())],
            None,
            DiagramOptions::default()
        )
        .err(),
        Some(DiagramError::Root(0)),
    );
}
