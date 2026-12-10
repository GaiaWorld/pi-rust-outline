//! 从两类公开视图核对 Rust 注释（comment）的语法证据、回调（callback）和提取结果。

#![cfg(feature = "syntax")]

use std::collections::BTreeMap;
use std::sync::Arc;

use pi_rust_outline::comments::{
    self, CommentCapture, CommentDiagnostic, CommentIndex, CommentIssue, CommentKind, CommentLimit,
    CommentLookupError, CommentOptions, CommentOwnership, CommentResponse, CommentSelection,
    CommentStatus, ExtractedKind,
};
use pi_rust_outline::outline::{FileOutline, OutlineName, OutlineNode};
use pi_rust_outline::source::{FileVersion, SourceText};
use pi_rust_outline::syntax::{ParsedFile, RustEdition};

const EDITION: RustEdition = RustEdition::Rust2021;

/// 用固定版本建立独立源码对象，便于核对同键异源情况。
fn source(text: &str) -> Arc<SourceText> {
    Arc::new(
        SourceText::from_bytes(
            FileVersion {
                file_id: 7,
                revision: 3,
            },
            text.as_bytes().to_vec(),
            text.len() as u32,
        )
        .unwrap(),
    )
}

/// 用大纲名称（outline name）辨识真正的大纲目标。
fn name<'a>(node: &OutlineNode<'a>) -> Option<&'a str> {
    match node.name() {
        OutlineName::Named { text, .. } => Some(text),
        _ => None,
    }
}

// @trace 1
/// 词元（token）保留原文和独立的 Rust 问题，恢复过程中仍能读取源码。
#[test]
fn test_raw_comments_and_rust_placement() {
    let input = source(concat!(
        "//! 根文档\r\n",
        "/* outer /* inner */ rest */\n",
        "const S: &str = \"// literal\";\n",
        "/// 合法字段的容器\nstruct S2 { /// field\n a: u8 }\n",
        "fn one() { //! 函数正文\n let _ = { //! 初始值\n 1 }; }\n",
        "unknown! { /// 未展开\n }\n",
        "/// 不允许\r继续\nfn two() {}\n",
        "/* unfinished /* nested */",
    ));
    let parsed = ParsedFile::parse(Arc::clone(&input), EDITION);
    let index = CommentIndex::from_syntax(&parsed);
    assert!(std::ptr::eq(index.source(), input.as_ref()));
    assert_eq!(index.key(), parsed.key());
    let all = index.comments().collect::<Vec<_>>();
    assert_eq!(all.len(), 9);
    assert_eq!(all[0].kind(), CommentKind::InnerLineDoc);
    assert_eq!(all[0].raw(), "//! 根文档\r");
    assert_eq!(all[0].body(), " 根文档");
    assert_eq!(
        all[0].owner().unwrap().syntax(&parsed).unwrap().kind_name(),
        "SOURCE_FILE"
    );
    assert_eq!(all[0].issue(), None);
    assert_eq!(all[1].body(), " outer /* inner */ rest ");
    assert_eq!(
        all[3].owner().unwrap().syntax(&parsed).unwrap().kind_name(),
        "RECORD_FIELD"
    );
    assert_eq!(
        all[4].owner().unwrap().syntax(&parsed).unwrap().kind_name(),
        "FN"
    );
    assert_eq!(all[5].issue(), Some(CommentIssue::InvalidDocPlacement));
    assert_eq!(all[6].issue(), Some(CommentIssue::UnresolvedDocPlacement));
    assert_eq!(all[7].issue(), Some(CommentIssue::BareCarriageReturn));
    assert_eq!(all[8].issue(), Some(CommentIssue::UnterminatedBlock));
    assert_eq!(all[8].raw(), "/* unfinished /* nested */");
    assert_eq!(all[8].body(), " unfinished /* nested */");
    assert!(!parsed.diagnostics().is_empty());
    let byte = all[3].body_span().start_byte();
    let at = input.span(byte, byte).unwrap();
    assert_eq!(
        index.comments_in(at).unwrap().next().unwrap().span(),
        all[3].span()
    );
    let foreign = source("---");
    let changed = SourceText::from_bytes(
        FileVersion {
            file_id: 8,
            revision: 3,
        },
        Vec::new(),
        0,
    )
    .unwrap();
    assert_eq!(
        index.comments_in(changed.span(0, 0).unwrap()).err(),
        Some(CommentLookupError::InvalidRange)
    );
    assert_eq!(
        index
            .comments_in(foreign.span(0, 0).unwrap())
            .unwrap()
            .count(),
        1
    );
    let ascii = source(&" ".repeat(input.text().len()));
    let inside_utf8 = all[0].body_span().start_byte() + 2;
    let bad = ascii.span(inside_utf8, inside_utf8).unwrap();
    let checked = index
        .extract(
            CommentSelection::One(all[0]),
            Default::default(),
            Some(&mut |_| {
                Ok(CommentResponse::Applied {
                    captures: Vec::new(),
                    diagnostics: vec![CommentDiagnostic {
                        span: bad,
                        message: "分割 UTF-8".into(),
                    }],
                })
            }),
        )
        .unwrap();
    assert_eq!(checked.runs()[0].status, CommentStatus::InvalidResponse);
    assert!(checked.runs()[0].diagnostics.is_empty());
}

// @trace 2
/// 大纲和具体语法树（CST）可共用资料，深度和来源用于精确双向查找。
#[test]
fn test_design_and_mermaid_link_to_the_same_declaration() {
    let input = source(concat!(
        "//@to_design: 读取输入\r\n",
        "// @to_design 同行第二条\r\n",
        "/// # 流程\r\n",
        "/// ``` mermaid\r\n",
        "/// flowchart LR\r\n",
        "///   A[读取] --> B[解析]\r\n",
        "/// ```\r\n",
        "#[inline]\r\nfn decode() {}\r\n",
    ));
    let (parsed, outline, extraction) =
        comments::parse_views(Arc::clone(&input), EDITION, Default::default(), None);
    let items = extraction.records().collect::<Vec<_>>();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].kind(), &ExtractedKind::Design);
    assert_eq!(input.slice(items[0].marker().unwrap()), Some("@to_design"));
    assert_eq!(items[0].text(), "读取输入");
    assert_eq!(items[1].text(), "同行第二条");
    assert_eq!(items[2].kind(), &ExtractedKind::Mermaid);
    assert_eq!(items[2].text(), "flowchart LR\n  A[读取] --> B[解析]");
    assert_eq!(items[2].parts().len(), 2);
    assert_eq!(
        input.slice(items[2].parts()[1]),
        Some("  A[读取] --> B[解析]")
    );
    assert_eq!(items[2].comments().len(), 4);
    let declaration = outline.roots().next().unwrap();
    let syntax = declaration.syntax(&parsed).unwrap();
    let texts = |items: Vec<comments::ExtractedComment<'_>>| {
        items
            .iter()
            .map(|item| item.text().to_owned())
            .collect::<Vec<_>>()
    };
    let expected = texts(items.clone());
    assert_eq!(
        texts(extraction.for_outline(&declaration).unwrap().collect()),
        expected
    );
    assert_eq!(
        texts(extraction.for_syntax(&syntax).unwrap().collect()),
        expected
    );
    assert_eq!(
        extraction
            .index()
            .for_outline(&declaration)
            .unwrap()
            .count(),
        7
    );
    for item in items {
        let owner = item.owner().unwrap();
        assert_eq!(owner.syntax(&parsed).unwrap().kind_name(), "FN");
        assert_eq!(name(&owner.outline(&outline).unwrap()), Some("decode"));
    }
    let rebuilt = outline.parse_syntax();
    let attached = extraction.records().next().unwrap().owner().unwrap();
    assert_eq!(
        attached.syntax(&rebuilt).unwrap().span(),
        declaration.span()
    );
    let foreign = ParsedFile::parse(source(input.text()), EDITION);
    assert_eq!(
        attached.syntax(&foreign).err(),
        Some(CommentLookupError::SourceMismatch)
    );
    assert_eq!(
        extraction.for_syntax(&foreign.root()).err(),
        Some(CommentLookupError::SourceMismatch)
    );
    let other_edition = ParsedFile::parse(Arc::clone(&input), RustEdition::Rust2024);
    assert_eq!(
        attached.syntax(&other_edition).err(),
        Some(CommentLookupError::ParseKeyMismatch)
    );
    assert!(extraction
        .runs()
        .iter()
        .all(|run| run.status == CommentStatus::NotRun));
}

/// `OutlineNode::comments` 直接借用同次解析绑定的注释（comment）及原始位置。
#[test]
fn test_outline_nodes_borrow_attached_comments() {
    let input = source(concat!(
        "//! 文件说明\r\n",
        "mod m {\r\n//! 模块说明\r\n",
        "//@to_design: 设计说明\r\n",
        "/// 函数说明\r\n",
        "/** 补充说明 */\r\n",
        "fn read() { let a = 0; /* 函数体 */ let _ = a; }\r\n",
        "fn plain() {}\r\n}\r\n",
        "fn incomplete(\r\n",
    ));
    let parsed = ParsedFile::parse(Arc::clone(&input), EDITION);
    let outline = FileOutline::from_parsed(&parsed);
    drop(parsed);
    assert!(!outline.diagnostics().is_empty());

    let module = outline.roots().find(|node| name(node) == Some("m")).unwrap();
    let module_comments: Vec<_> = module.comments().map(|comment| comment.raw()).collect();
    assert_eq!(module_comments, ["//! 模块说明\r"]);

    let function = module
        .children()
        .find(|node| name(node) == Some("read"))
        .unwrap();
    let comments = function.comments();
    assert_eq!(comments.len(), 3);
    let expected = [
        (
            "//@to_design: 设计说明\r",
            "@to_design: 设计说明",
            CommentOwnership::AdjacentDeclaration,
        ),
        ("/// 函数说明\r", " 函数说明", CommentOwnership::RustDoc),
        ("/** 补充说明 */", " 补充说明 ", CommentOwnership::RustDoc),
    ];
    for (comment, (raw, body, ownership)) in comments.zip(expected) {
        let start = input.text().find(raw).unwrap() as u32;
        assert_eq!(
            comment.span(),
            input.span(start, start + raw.len() as u32).unwrap()
        );
        assert_eq!(comment.raw(), raw);
        assert_eq!(comment.body(), body);
        assert!(std::ptr::eq(comment.raw(), input.slice(comment.span()).unwrap()));
        let original_body = input.slice(comment.body_span()).unwrap();
        assert!(std::ptr::eq(comment.body(), original_body));
        let owner = comment.owner().unwrap();
        assert_eq!(owner.ownership(), ownership);
        assert_eq!(owner.outline(&outline).unwrap().index(), function.index());
    }
    let plain = module
        .children()
        .find(|node| name(node) == Some("plain"))
        .unwrap();
    assert_eq!(plain.comments().len(), 0);

    let from_source = FileOutline::parse(input, EDITION);
    assert_eq!(
        from_source
            .nodes()
            .find(|node| name(node) == Some("read"))
            .unwrap()
            .comments()
            .len(),
        expected.len()
    );
}

// @trace 3
/// 合格组同步运行一次。无效自定义范围、错误和 Rust 违规分别可见。
#[test]
fn test_custom_hooks_are_scoped_synchronous_and_atomic() {
    let input = source(concat!(
        "/// good\n/// section\nfn good() {}\n",
        "/// skipped\rbroken\n/// choose alone\nfn skip() {}\n",
        "// bad return\n",
        "// failed callback\n",
        "// unused format\n",
        "// valid after failures\n",
    ));
    let outside = input.span(0, 1).unwrap();
    let mut seen = Vec::new();
    let options = CommentOptions {
        builtins: false,
        ..Default::default()
    };
    let (parsed, outline, result) = comments::parse_views(
        Arc::clone(&input),
        EDITION,
        options,
        Some(&mut |group| {
            let comments = group.comments().collect::<Vec<_>>();
            let first = comments[0];
            seen.push(first.body().to_owned());
            match first.body().trim() {
                "good" => Ok(CommentResponse::Applied {
                    captures: vec![CommentCapture {
                        category: "doc".into(),
                        parts: comments.iter().map(|item| item.body_span()).collect(),
                        fields: BTreeMap::from([("rule".into(), "example".into())]),
                    }],
                    diagnostics: vec![CommentDiagnostic {
                        span: comments[1].body_span(),
                        message: "检查正文".into(),
                    }],
                }),
                "bad return" => Ok(CommentResponse::Applied {
                    captures: vec![CommentCapture {
                        category: "out".into(),
                        parts: vec![outside],
                        fields: BTreeMap::new(),
                    }],
                    diagnostics: vec![CommentDiagnostic {
                        span: first.body_span(),
                        message: "同组不提交".into(),
                    }],
                }),
                "failed callback" => Err("本组拒绝".into()),
                "unused format" => Ok(CommentResponse::NotApplicable),
                _ => Ok(CommentResponse::Applied {
                    captures: vec![],
                    diagnostics: vec![],
                }),
            }
        }),
    );
    assert_eq!(
        seen,
        [
            " good",
            " bad return",
            " failed callback",
            " unused format",
            " valid after failures"
        ]
    );
    let runs = result.runs();
    assert_eq!(runs.len(), 6);
    assert_eq!(runs[0].status, CommentStatus::Violations);
    assert_eq!(input.slice(runs[0].diagnostics[0].span), Some(" section"));
    assert!(matches!(
        runs[1].status,
        CommentStatus::Skipped {
            issue: CommentIssue::BareCarriageReturn,
            ..
        }
    ));
    assert_eq!(runs[2].status, CommentStatus::InvalidResponse);
    assert!(runs[2].diagnostics.is_empty());
    assert_eq!(runs[3].status, CommentStatus::Failed("本组拒绝".into()));
    assert_eq!(runs[4].status, CommentStatus::NotApplicable);
    assert_eq!(runs[5].status, CommentStatus::Passed);
    assert_eq!(result.records().len(), 1);
    let item = result.records().next().unwrap();
    assert_eq!(item.kind(), &ExtractedKind::Custom("doc".into()));
    assert_eq!(item.text(), " good\n section");
    assert_eq!(
        item.fields().get("rule").map(String::as_str),
        Some("example")
    );
    assert_eq!(
        name(&item.owner().unwrap().outline(&outline).unwrap()),
        Some("good")
    );
    assert!(item.owner().unwrap().syntax(&parsed).is_ok());
    let selected = result
        .index()
        .comments()
        .find(|item| item.body() == " choose alone")
        .unwrap();
    let mut chosen = 0;
    let partial = result
        .index()
        .extract(
            CommentSelection::One(selected),
            options,
            Some(&mut |group| {
                chosen += group.comments().len();
                Ok(CommentResponse::NotApplicable)
            }),
        )
        .unwrap();
    assert_eq!(chosen, 1);
    assert_eq!(partial.runs()[0].status, CommentStatus::NotApplicable);
}

// @trace 4
/// 设计标记的相邻声明证据遵守空行、词法容器和真实词元边界。
#[test]
fn test_design_markers_keep_unattached_content() {
    let (_, outline, result) = comments::parse_views(
        source(concat!(
            "// @to_design: detached\n\nstruct NotAttached;\n",
            "const SAMPLE: &str = \"//@to_design: literal\"; // @to_design trailing\n",
            "fn next() {}\n",
            "// @to_design allowed\nimpl NotAttached {\n",
            "  // @to_design: method\n  #[allow(dead_code)]\n  fn act(&self) {}\n",
            "}\n",
            "// @to_design_empty is not a marker\n",
            "// @to_design\nstruct Empty;\n",
        )),
        EDITION,
        Default::default(),
        None,
    );
    let items = result.records().collect::<Vec<_>>();
    assert_eq!(
        items.iter().map(|item| item.text()).collect::<Vec<_>>(),
        ["detached", "trailing", "allowed", "method", ""]
    );
    assert!(items[..3].iter().all(|item| item.owner().is_none()));
    assert_eq!(
        items[3].owner().unwrap().ownership(),
        CommentOwnership::AdjacentDeclaration
    );
    assert_eq!(
        name(&items[3].owner().unwrap().outline(&outline).unwrap()),
        Some("act")
    );
    assert_eq!(
        name(&items[4].owner().unwrap().outline(&outline).unwrap()),
        Some("Empty")
    );
    assert_eq!(
        items[4].parts()[0].start_byte(),
        items[4].parts()[0].end_byte()
    );

    for missing in ["fn", "struct"] {
        let mut called = 0;
        let (tree, result) = comments::parse_syntax(
            source(&format!("//@to_design body\n/// doc\n{missing}\n")),
            EDITION,
            Default::default(),
            Some(&mut |_| {
                called += 1;
                Ok(CommentResponse::NotApplicable)
            }),
        );
        assert!(!tree.diagnostics().is_empty());
        assert_eq!(called, 1);
        assert!(result.records().next().unwrap().owner().is_none());
        assert_eq!(
            result.index().comments().last().unwrap().issue(),
            Some(CommentIssue::UnresolvedDocPlacement)
        );
    }
    let (_, result) = comments::parse_syntax(
        source("\u{feff}//@to_design before\nfn first() {}\n\u{feff}//@to_design mid\nfn second() {}\n"),
        EDITION,
        Default::default(),
        None,
    );
    let markers = result.records().collect::<Vec<_>>();
    assert_eq!(markers.len(), 2);
    assert!(markers[0].owner().is_some());
    assert!(markers[1].owner().is_none());
}

// @trace 5
/// 支持多种明确闭合围栏（fenced code block）、空块和原始行位置。
#[test]
fn test_mermaid_fences_are_closed_and_scoped() {
    let input = source(concat!(
        "/**\n * \\text\n * ~~~~ mermaid\n * a --> b\n * ~~~~~\n * ```mermaid\n * ```\n */\nfn block() {}\n",
        "/// ````rust\n/// ```mermaid\n/// hidden\n/// ```\n/// ````\n",
        "/// ```mermaid title\n/// open\nfn later() {}\n",
    ));
    let (outline, report) =
        comments::parse_outline(Arc::clone(&input), EDITION, Default::default(), None);
    let items = report.records().collect::<Vec<_>>();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].text(), "a --> b");
    assert_eq!(input.slice(items[0].parts()[0]), Some("a --> b"));
    assert_eq!(items[1].text(), "");
    assert!(items[1].parts().is_empty());
    assert_eq!(input.slice(items[1].marker().unwrap()), Some("```mermaid"));
    assert_eq!(
        name(&items[1].owner().unwrap().outline(&outline).unwrap()),
        Some("block")
    );
    assert_eq!(
        input.slice(report.runs()[1].unclosed_mermaid.unwrap()),
        Some("```mermaid title")
    );
}

// @trace 6
/// 精确选择、预算边界、显式重建及大纲未投影原因可独立复验。
#[test]
fn test_independent_selection_budget_and_outline_context() {
    let text = "//@to_design one\nfn first() { let n = 0; /* local */ let _ = n; }\n//@to_design two\nfn second() {}\n";
    let (tree, result) = comments::parse_syntax(source(text), EDITION, Default::default(), None);
    assert_eq!(result.records().len(), 2);
    let outline = pi_rust_outline::outline::FileOutline::from_parsed(&tree);
    let rebuilt = CommentIndex::from_outline(&outline);
    let local = rebuilt
        .comments()
        .find(|item| item.body().contains("local"))
        .unwrap();
    assert_eq!(
        name(&local.outline_context(&outline).unwrap().unwrap()),
        Some("first")
    );
    assert_eq!(
        local.lexical_parent().unwrap().ownership(),
        CommentOwnership::Lexical
    );
    assert_eq!(
        local.owner().unwrap().outline(&outline).err(),
        Some(CommentLookupError::NoOutlineNode)
    );
    let selected = result
        .index()
        .extract(CommentSelection::One(local), Default::default(), None)
        .unwrap();
    assert_eq!(selected.runs().len(), 1);
    assert_eq!(selected.runs()[0].span, local.span());
    let exact = rebuilt.comments().next().unwrap().owner().unwrap();
    let by_owner = rebuilt
        .extract(CommentSelection::Owner(exact), Default::default(), None)
        .unwrap();
    assert_eq!(by_owner.records().len(), 1);
    assert_eq!(by_owner.records().next().unwrap().text(), "one");
    let group = rebuilt.groups().last().unwrap();
    let by_group = rebuilt
        .extract(CommentSelection::Group(group), Default::default(), None)
        .unwrap();
    assert_eq!(by_group.records().next().unwrap().text(), "two");
    let mut calls = 0;
    let before = rebuilt
        .extract(
            CommentSelection::All,
            CommentOptions {
                max_groups: 1,
                ..Default::default()
            },
            Some(&mut |_| {
                calls += 1;
                Ok(CommentResponse::NotApplicable)
            }),
        )
        .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(
        before.limit_reached(),
        Some(CommentLimit::Groups(local.span()))
    );
    assert_eq!(before.records().len(), 1);
    let records = rebuilt
        .extract(
            CommentSelection::All,
            CommentOptions {
                max_records: 1,
                ..Default::default()
            },
            None,
        )
        .unwrap();
    assert_eq!(
        records.limit_reached(),
        Some(CommentLimit::Records(
            group.comments().next().unwrap().span()
        ))
    );
    let bytes = rebuilt
        .extract(
            CommentSelection::All,
            CommentOptions {
                max_output_bytes: 0,
                ..Default::default()
            },
            None,
        )
        .unwrap();
    assert!(matches!(
        bytes.limit_reached(),
        Some(CommentLimit::Bytes(_))
    ));
    assert_eq!(bytes.records().len(), 0);
    assert!(bytes.runs().is_empty());
    let first = rebuilt.comments().next().unwrap();
    let at_once = CommentSelection::One(first);
    let exact_bytes = 4 * 24 + "one".len();
    for (max_output_bytes, saved) in [(exact_bytes - 1, 0), (exact_bytes, 1)] {
        let budget = CommentOptions {
            max_output_bytes,
            ..Default::default()
        };
        let output = rebuilt.extract(at_once, budget, None).unwrap();
        assert_eq!(output.records().len(), saved);
    }
    let mut cancelled_calls = 0;
    let cancelled = rebuilt
        .extract(
            CommentSelection::All,
            Default::default(),
            Some(&mut |_| {
                cancelled_calls += 1;
                Ok(if cancelled_calls == 2 {
                    CommentResponse::Stop
                } else {
                    CommentResponse::NotApplicable
                })
            }),
        )
        .unwrap();
    assert_eq!(
        cancelled.limit_reached(),
        Some(CommentLimit::Cancelled(local.span()))
    );
    assert_eq!(cancelled_calls, 2);
    assert_eq!(cancelled.records().len(), 1);
    assert_eq!(cancelled.runs().len(), 1);
}

// @trace 7
/// 外层文档的准入取决于表达式实际角色，按 Rust 编译器（rustc）的规则可复验。
#[test]
fn test_outer_docs_follow_expression_roles() {
    let input = source(concat!(
        "struct S { n: usize }\n",
        "fn consume(_: usize) {}\n",
        "fn f() {\n",
        "  /// statement\n  if true {}\n",
        "  let _ = [/// array\n    1];\n",
        "  let _ = (/// tuple\n    2,);\n",
        "  consume(/// argument\n    3);\n",
        "  let _ = S { /// field\n    n: 4 };\n",
        "  let _ = /// initializer\n  5;\n",
        "  /// operand\n  6 + 7;\n",
        "  let _ = { /// tail\n    8 };\n",
        "  let _ = [/// repeat value\n    1; /// repeat count\n    2];\n",
        "}\n",
    ));
    let mut called = Vec::new();
    let (parsed, capture) = comments::parse_syntax(
        input,
        EDITION,
        Default::default(),
        Some(&mut |group| {
            called.extend(group.comments().map(|item| item.body().trim().to_owned()));
            Ok(CommentResponse::NotApplicable)
        }),
    );
    assert_eq!(
        called,
        ["statement", "array", "tuple", "argument", "field", "tail"]
    );
    let raw = capture.index().comments().collect::<Vec<_>>();
    for (index, shape) in [
        (0, "IF_EXPR"),
        (1, "LITERAL"),
        (3, "LITERAL"),
        (4, "RECORD_EXPR_FIELD"),
        (7, "LITERAL"),
    ] {
        let owner = raw[index].owner().unwrap().syntax(&parsed).unwrap();
        assert_eq!(owner.kind_name(), shape);
    }
    for index in [5, 6, 8, 9] {
        assert_eq!(raw[index].issue(), Some(CommentIssue::InvalidDocPlacement));
        assert!(matches!(
            capture.runs()[index].status,
            CommentStatus::Skipped { .. }
        ));
    }
}

// @trace 8
/// 列表或引用内的围栏不属于文档直接展示的 Mermaid 片段。
#[test]
fn test_mermaid_omits_nested_markdown_fences() {
    let (_, capture) = comments::parse_syntax(
        source(concat!(
            "/// - 项\n",
            "///   ~~~mermaid\n///   nested\n///   ~~~\n",
            "///\n",
            "/// > ~~~mermaid\n/// > quoted\n/// > ~~~\n",
            "///\n",
            "/// <!--\n/// ~~~mermaid\n/// hidden comment\n/// ~~~\n/// -->\n",
            "/// <pre>\n/// ~~~mermaid\n/// hidden pre\n/// ~~~\n/// </pre>\n",
            "/// ~~~mermaid\n/// direct\n/// ~~~\n",
            "/// A paragraph\n/// 2. continues the paragraph\n",
            "///    ~~~mermaid\n/// top level\n///    ~~~\n",
            "fn outside() {}\n",
        )),
        EDITION,
        Default::default(),
        None,
    );
    assert_eq!(
        capture
            .records()
            .map(|record| record.text())
            .collect::<Vec<_>>(),
        ["direct", "top level"]
    );
    assert!(capture.runs()[0].unclosed_mermaid.is_none());
    for source_text in [
        "/// -\tItem\n///   ~~~mermaid\n///   A --> B\n///   ~~~\npub fn f() {}\n",
        "/// Paragraph\n/// 2. Continuation\n///    ~~~mermaid\n///    A --> B\n///    ~~~\npub fn f() {}\n",
        "/// - Item\n/// ---\n///   ~~~mermaid\n///   A --> B\n///   ~~~\npub fn f() {}\n",
    ] {
        let (_, result) = comments::parse_syntax(source(source_text), EDITION, Default::default(), None);
        assert_eq!(result.records().len(), 1, "{source_text}");
        let extraction = result.records().next().unwrap();
        assert_eq!(extraction.text(), "A --> B");
        assert_eq!(result.index().source().slice(extraction.parts()[0]), Some("A --> B"));
    }
}

// @trace 9
/// Rust 空白（whitespace）词元可连接相邻的文档及设计标记。
#[test]
fn test_rust_whitespace_preserves_groups_and_design_ownership() {
    let (_, outline, capture) = comments::parse_views(
        source(concat!(
            "//@to_design: linked\n",
            "\u{200e} /// first\n",
            "\u{200f} /// second\n",
            "fn same() {}\n",
        )),
        EDITION,
        Default::default(),
        None,
    );
    assert_eq!(
        capture
            .index()
            .groups()
            .map(|group| group.comments().len())
            .collect::<Vec<_>>(),
        [1, 2]
    );
    let item = capture.records().next().unwrap();
    assert_eq!(item.text(), "linked");
    assert_eq!(
        name(&item.owner().unwrap().outline(&outline).unwrap()),
        Some("same")
    );
}
