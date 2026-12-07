//! 通过公开接口（API）验证单文件大纲（file outline）与语法节点的按需定位（on-demand lookup）。
//! 夹具（fixture）全在内存中构造，同一组断言可在原生进程和浏览器专用工作线程
//! （Dedicated Web Worker）执行。

#![cfg(feature = "syntax")]

use std::sync::Arc;

use pi_rust_outline::outline::{
    FileOutline, ModuleForm, OutlineLinkError, OutlineName, OutlineNode, OutlineNodeKind,
    UseTreeForm,
};
use pi_rust_outline::source::{FileInput, FileVersion, SourceSpan, SourceText};
use pi_rust_outline::syntax::{ParsedFile, RustEdition};

const VERSION: FileVersion = FileVersion {
    file_id: 31,
    revision: 7,
};

/// 以完整字节建立指定文件版本（file version）的共享原文。
fn source_text(text: &str, version: FileVersion) -> Arc<SourceText> {
    let bytes = text.as_bytes().to_vec();
    let length = bytes.len() as u32;
    Arc::new(SourceText::from_bytes(version, bytes, length).expect("夹具原文合法"))
}

/// 用固定的 Rust 版本（edition）从完整源码构造大纲。
fn parse_outline(text: &str) -> FileOutline {
    FileOutline::parse(source_text(text, VERSION), RustEdition::Rust2021)
}

/// 用大纲实际持有的源码文本（source text）核对可选范围。
fn original(outline: &FileOutline, span: Option<SourceSpan>) -> Option<&str> {
    span.map(|span| {
        outline
            .source()
            .slice(span)
            .expect("范围必须可在同一原文读取")
    })
}

/// 提取已确认的名称，并用同一原文核对返回的借用和位置。
fn declared_name<'a>(outline: &FileOutline, node: &OutlineNode<'a>) -> Option<&'a str> {
    match node.name() {
        OutlineName::Named { text, span } => {
            assert_eq!(original(outline, Some(span)), Some(text));
            Some(text)
        }
        OutlineName::Missing | OutlineName::Unnamed => None,
        _ => panic!("夹具只涉及已知的大纲名称（outline name）状态"),
    }
}

// @trace 1
/// `FileOutline::parse` 与 `from_parsed` 对整份和分块接收后完成的源码给出相同条目、
/// 同序诊断和原文字节。释放 `ParsedFile` 后验证单文件大纲（file outline）的独立持有。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_constructors_preserve_same_parse_and_independent_diagnostics() {
    let raw = "#![allow(dead_code)]\r\nmod 中文;\r\nfn broken() { let _ =; }\r\nfn after() {}\r\n";
    let contiguous = parse_outline(raw);

    let cut = raw.find('中').unwrap() + 1;
    let bytes = raw.as_bytes();
    let len = bytes.len() as u32;
    let mut input = FileInput::begin(VERSION, Some(len), len).unwrap();
    assert_eq!(input.push_chunk(0, &bytes[..cut]), Ok(cut as u32));
    assert_eq!(input.push_chunk(cut as u32, &bytes[cut..]), Ok(len));
    let source = Arc::new(input.finish().unwrap());
    let parsed = ParsedFile::parse(Arc::clone(&source), RustEdition::Rust2021);
    let outline = FileOutline::from_parsed(&parsed);
    assert!(std::ptr::eq(outline.source(), parsed.source()));
    assert_eq!(outline.key(), parsed.key());
    assert_eq!(contiguous.key(), outline.key());
    assert_eq!(outline.source().text().as_bytes(), bytes);

    let observed: Vec<_> = parsed
        .diagnostics()
        .iter()
        .map(|diagnostic| (diagnostic.span(), diagnostic.message().to_owned()))
        .collect();
    let semicolon = raw.find("=;").unwrap() as u32 + 1;
    assert_eq!(observed.len(), 2);
    assert_eq!(observed[0].0, source.span(semicolon, semicolon));
    assert_eq!(observed[0].1, "expected expression");
    assert_eq!(observed[1].0, source.span(semicolon + 1, semicolon + 1));
    assert_eq!(observed[1].1, "expected SEMICOLON");
    assert_ne!(
        outline.diagnostics()[0].message().as_ptr(),
        parsed.diagnostics()[0].message().as_ptr(),
    );
    drop(parsed);
    drop(source);

    for candidate in [&outline, &contiguous] {
        let declarations: Vec<_> = candidate
            .nodes()
            .map(|node| {
                (
                    declared_name(candidate, &node).unwrap(),
                    original(candidate, node.span()).unwrap(),
                )
            })
            .collect();
        assert_eq!(
            declarations,
            [
                ("中文", "mod 中文;"),
                ("broken", "fn broken() { let _ =; }"),
                ("after", "fn after() {}"),
            ]
        );
        assert_eq!(candidate.diagnostics().len(), observed.len());
        for (diagnostic, (span, message)) in candidate.diagnostics().iter().zip(&observed) {
            assert_eq!(diagnostic.span(), *span);
            assert_eq!(diagnostic.message(), message);
        }
        let attributes: Vec<_> = candidate
            .attributes()
            .map(|span| original(candidate, Some(span)).unwrap())
            .collect();
        assert_eq!(attributes, ["#![allow(dead_code)]"]);
    }
}

// @trace 2
/// `roots`、`nodes`、`parent`、`children` 和 `descendants` 保持同名条目的各自
/// 位置、真实上级及源码顺序。`index()` 对应同一份大纲中全量遍历的零基位置。
/// 属性（attribute）和可见性（visibility）按所属条目读取。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_traversal_retains_lexical_containers_and_original_ranges() {
    let raw = concat!(
        "#![allow(dead_code)]\r\n",
        "/// 中文\r\n#[cfg(any())]\r\nmod group {\r\n",
        "    #![allow(unused)]\r\n",
        "    #[allow(unused)] pub(in crate::group) fn r#type() {\r\n",
        "        #![allow(unused)]\r\n",
        "        fn local() {} { #![allow(unused)] mod nested; } let _ = {};\r\n",
        "    }\r\n}\r\n",
        "mod group;\r\n",
    );
    let outline = parse_outline(raw);
    assert!(outline.diagnostics().is_empty());
    let roots: Vec<_> = outline.roots().collect();
    assert_eq!(roots.len(), 2);
    assert_eq!([roots[0].index(), roots[1].index()], [0, 5]);
    assert_eq!(declared_name(&outline, &roots[0]), Some("group"));
    assert_eq!(declared_name(&outline, &roots[1]), Some("group"));
    assert!(matches!(
        roots[0].kind(),
        OutlineNodeKind::Module(ModuleForm::Inline)
    ));
    assert!(matches!(
        roots[1].kind(),
        OutlineNodeKind::Module(ModuleForm::OutOfLine)
    ));
    assert_ne!(roots[0].span(), roots[1].span());
    assert!(roots.iter().all(|node| node.parent().is_none()));
    assert!(roots[1].children().next().is_none());
    assert_eq!(
        original(&outline, roots[0].signature_span()),
        Some("mod group")
    );
    assert_eq!(
        original(&outline, roots[1].signature_span()),
        Some("mod group")
    );
    assert!(roots[1].body_span().is_none());
    assert!(original(&outline, roots[0].span())
        .unwrap()
        .starts_with("/// 中文\r\n#[cfg(any())]"));

    let all: Vec<_> = outline
        .nodes()
        .enumerate()
        .map(|(index, node)| {
            assert_eq!(node.index(), index);
            declared_name(&outline, &node)
        })
        .collect();
    assert_eq!(
        all,
        [
            Some("group"),
            Some("r#type"),
            Some("local"),
            None,
            Some("nested"),
            Some("group")
        ]
    );
    let descendants: Vec<_> = roots[0]
        .descendants()
        .map(|node| declared_name(&outline, &node))
        .collect();
    assert_eq!(descendants, &all[1..5]);
    let functions: Vec<_> = roots[0].children().collect();
    assert_eq!(functions.len(), 1);
    let fun = &functions[0];
    assert_eq!(fun.parent().unwrap().span(), roots[0].span());
    assert_eq!(
        original(&outline, fun.visibility_span()),
        Some("pub(in crate::group)")
    );
    assert_eq!(
        original(&outline, fun.signature_span()),
        Some("pub(in crate::group) fn r#type()")
    );
    let local: Vec<_> = fun.children().collect();
    assert_eq!(local.len(), 2);
    assert_eq!(local[0].parent().unwrap().span(), fun.span());
    assert_eq!(declared_name(&outline, &local[0]), Some("local"));
    assert!(local[0].descendants().next().is_none());
    assert!(matches!(local[1].kind(), OutlineNodeKind::Block));
    assert_eq!(local[1].parent().unwrap().span(), fun.span());
    assert_eq!(
        original(&outline, local[1].body_span()),
        Some("{ #![allow(unused)] mod nested; }")
    );
    let nested: Vec<_> = local[1].children().collect();
    assert_eq!(nested.len(), 1);
    assert_eq!(nested[0].parent().unwrap().span(), local[1].span());
    assert_eq!(declared_name(&outline, &nested[0]), Some("nested"));

    let attributes = |node: &OutlineNode<'_>| {
        node.attributes()
            .map(|span| original(&outline, Some(span)).unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        attributes(&roots[0]),
        ["#[cfg(any())]", "#![allow(unused)]"]
    );
    assert_eq!(attributes(fun), ["#[allow(unused)]", "#![allow(unused)]"]);
    assert_eq!(attributes(&local[1]), ["#![allow(unused)]"]);
    assert!(attributes(&nested[0]).is_empty());
}

// @trace 3
/// 声明、关联项（associated item）和字段按对应的语法容器归属。
/// 用真实原文核对元组结构体的签名（signature）、主体（body）和 `impl` 的分段范围。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_declaration_kinds_and_type_ranges() {
    let outline = parse_outline(concat!(
        "pub struct Tuple<T>(#[cfg(any())] pub T) where T: Copy;\n",
        "struct Record { pub field: i32 }\n",
        "union Either { a: i32, b: u32 }\n",
        "enum Choice { Unit, Tuple(u8), Record { value: u8 } }\n",
        "type Alias<T> = Tuple<T>;\n",
        "const _ : i32 = 2; static TOP: i32 = 1 + 2;\n",
        "trait AliasTrait = Copy;\n",
        "trait Work<T> where T: Copy { type Output: Copy; const VALUE: u8; fn run(); }\n",
        "impl<T> Work<T> for Tuple<T> where T: Copy { type Output = T; }\n",
        "impl Tuple<u8> { fn method() {} }\n",
    ));
    let roots: Vec<_> = outline.roots().collect();
    assert_eq!(roots.len(), 11);
    assert!(matches!(roots[0].kind(), OutlineNodeKind::Struct));
    assert_eq!(
        original(&outline, roots[0].signature_span()),
        Some("pub struct Tuple<T>(#[cfg(any())] pub T) where T: Copy")
    );
    assert!(roots[0].body_span().is_none());
    let field = roots[0].children().next().unwrap();
    assert!(matches!(field.kind(), OutlineNodeKind::Field));
    assert!(matches!(field.name(), OutlineName::Unnamed));
    assert_eq!(original(&outline, field.visibility_span()), Some("pub"));
    assert_eq!(original(&outline, field.signature_span()), Some("pub T"));
    assert_eq!(
        original(&outline, roots[1].body_span()),
        Some("{ pub field: i32 }")
    );
    assert!(matches!(roots[2].kind(), OutlineNodeKind::Union));
    assert_eq!(
        roots[2]
            .children()
            .map(|node| declared_name(&outline, &node))
            .collect::<Vec<_>>(),
        [Some("a"), Some("b")]
    );

    assert!(matches!(roots[3].kind(), OutlineNodeKind::Enum));
    let variants: Vec<_> = roots[3].children().collect();
    assert_eq!(
        variants
            .iter()
            .map(|node| declared_name(&outline, node))
            .collect::<Vec<_>>(),
        [Some("Unit"), Some("Tuple"), Some("Record")]
    );
    assert!(variants
        .iter()
        .all(|node| matches!(node.kind(), OutlineNodeKind::Variant)));
    assert!(matches!(
        variants[1].children().next().unwrap().name(),
        OutlineName::Unnamed
    ));
    assert_eq!(
        declared_name(&outline, &variants[2].children().next().unwrap()),
        Some("value")
    );
    assert!(matches!(roots[4].kind(), OutlineNodeKind::TypeAlias));
    assert_eq!(
        original(&outline, roots[4].signature_span()),
        Some("type Alias<T> = Tuple<T>")
    );
    assert!(matches!(roots[5].kind(), OutlineNodeKind::Const));
    assert!(matches!(roots[5].name(), OutlineName::Unnamed));
    assert_eq!(original(&outline, roots[5].body_span()), Some("2"));
    assert!(matches!(roots[6].kind(), OutlineNodeKind::Static));
    assert_eq!(original(&outline, roots[6].body_span()), Some("1 + 2"));
    assert!(matches!(roots[7].kind(), OutlineNodeKind::TraitAlias));
    assert!(matches!(roots[8].kind(), OutlineNodeKind::Trait));
    let items: Vec<_> = roots[8].children().collect();
    assert_eq!(
        items
            .iter()
            .map(|node| declared_name(&outline, node))
            .collect::<Vec<_>>(),
        [Some("Output"), Some("VALUE"), Some("run")]
    );
    assert!(matches!(items[0].kind(), OutlineNodeKind::TypeAlias));
    assert!(matches!(items[1].kind(), OutlineNodeKind::Const));
    assert!(matches!(items[2].kind(), OutlineNodeKind::Function));
    assert_eq!(
        original(&outline, items[2].signature_span()),
        Some("fn run()")
    );

    let OutlineNodeKind::Impl {
        for_span,
        trait_span,
        self_type_span,
    } = roots[9].kind()
    else {
        panic!("需要特征实现（trait impl）条目");
    };
    assert_eq!(original(&outline, for_span), Some("for"));
    assert_eq!(original(&outline, trait_span), Some("Work<T>"));
    assert_eq!(original(&outline, self_type_span), Some("Tuple<T>"));
    assert_eq!(
        original(&outline, roots[9].signature_span()),
        Some("impl<T> Work<T> for Tuple<T> where T: Copy")
    );
    let OutlineNodeKind::Impl {
        for_span,
        trait_span,
        self_type_span,
    } = roots[10].kind()
    else {
        panic!("需要固有实现（inherent impl）条目");
    };
    assert!(for_span.is_none() && trait_span.is_none());
    assert_eq!(original(&outline, self_type_span), Some("Tuple<u8>"));
    assert_eq!(
        declared_name(&outline, &roots[10].children().next().unwrap()),
        Some("method")
    );
}

// @trace 4
/// `OutlineNode::kind` 保留导入树（use tree）与外部库声明的原路径、别名状态和归属。
/// 残缺分支仍可读取已经写出的路径，外部项块仍可独立遍历。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_imports_and_extern_declarations_preserve_explicit_evidence() {
    let outline = parse_outline(concat!(
        "pub use pkg::{self, original as renamed, item as _, branch::{*, tail}, broken::};\n",
        "extern crate old_name as local;\n",
        "unsafe extern \"C\" { #![allow(unused)] static ITEM: i32; fn foreign(); type Foreign; }\n",
        "use pkg::unready as;\n",
    ));
    let roots: Vec<_> = outline.roots().collect();
    assert_eq!(roots.len(), 4);
    assert!(matches!(roots[0].kind(), OutlineNodeKind::Use));
    assert_eq!(original(&outline, roots[0].visibility_span()), Some("pub"));
    let group = roots[0].children().next().unwrap();
    let OutlineNodeKind::UseTree {
        form: UseTreeForm::Group,
        path_span,
        alias: None,
    } = group.kind()
    else {
        panic!("需要组导入（grouped import）");
    };
    assert_eq!(original(&outline, path_span), Some("pkg"));
    let branches: Vec<_> = group.children().collect();
    assert_eq!(branches.len(), 5);
    let OutlineNodeKind::UseTree {
        form: UseTreeForm::Path,
        path_span,
        alias: None,
    } = branches[0].kind()
    else {
        panic!("需要无别名的直接路径（path）");
    };
    assert_eq!(original(&outline, path_span), Some("self"));
    let OutlineNodeKind::UseTree {
        form: UseTreeForm::Path,
        path_span,
        alias: Some(OutlineName::Named { text, span }),
    } = branches[1].kind()
    else {
        panic!("需要具名别名（alias）");
    };
    assert_eq!(original(&outline, path_span), Some("original"));
    assert_eq!(text, "renamed");
    assert_eq!(original(&outline, Some(span)), Some("renamed"));
    assert!(matches!(
        branches[2].kind(),
        OutlineNodeKind::UseTree {
            form: UseTreeForm::Path,
            alias: Some(OutlineName::Unnamed),
            ..
        }
    ));
    let branch: Vec<_> = branches[3].children().collect();
    assert_eq!(branch.len(), 2);
    assert!(matches!(
        branch[0].kind(),
        OutlineNodeKind::UseTree {
            form: UseTreeForm::Glob,
            path_span: None,
            alias: None,
        }
    ));
    assert_eq!(original(&outline, branch[1].span()), Some("tail"));
    assert_eq!(branch[0].parent().unwrap().span(), branches[3].span());
    let OutlineNodeKind::UseTree {
        form: UseTreeForm::Incomplete,
        path_span,
        ..
    } = branches[4].kind()
    else {
        panic!("需要残缺导入分支");
    };
    assert_eq!(original(&outline, path_span), Some("broken::"));

    let OutlineNodeKind::ExternCrate {
        crate_name_span,
        alias: Some(OutlineName::Named { text, span }),
    } = roots[1].kind()
    else {
        panic!("需要带别名的外部库声明");
    };
    assert_eq!(original(&outline, crate_name_span), Some("old_name"));
    assert_eq!(declared_name(&outline, &roots[1]), Some("old_name"));
    assert_eq!(text, "local");
    assert_eq!(original(&outline, Some(span)), Some("local"));
    assert!(matches!(roots[2].kind(), OutlineNodeKind::ExternBlock));
    assert_eq!(
        roots[2]
            .children()
            .map(|node| declared_name(&outline, &node))
            .collect::<Vec<_>>(),
        [Some("ITEM"), Some("foreign"), Some("Foreign")]
    );
    let broken = roots[3].children().next().unwrap();
    assert!(matches!(
        broken.kind(),
        OutlineNodeKind::UseTree {
            alias: Some(OutlineName::Missing),
            ..
        }
    ));
    assert!(!outline.diagnostics().is_empty());

    let absolute = parse_outline("use ::{x}; use ::*; use pkg::?::tail; use ::std::convert;");
    let branches: Vec<_> = absolute
        .roots()
        .map(|node| node.children().next().unwrap())
        .collect();
    assert_eq!(branches.len(), 4);
    for (index, expected) in ["::", "::", "pkg::?::tail", "::std::convert"]
        .into_iter()
        .enumerate()
    {
        let OutlineNodeKind::UseTree {
            form, path_span, ..
        } = branches[index].kind()
        else {
            panic!("需要导入树（use tree）分支");
        };
        assert!(matches!(
            (index, form),
            (0, UseTreeForm::Group)
                | (1, UseTreeForm::Glob)
                | (2, UseTreeForm::Incomplete)
                | (3, UseTreeForm::Path)
        ));
        assert_eq!(original(&absolute, path_span), Some(expected));
    }
}

// @trace 5
/// `signature_span` 和 `body_span` 按语法角色划分泛型、宏参数和宏词元树（token tree）。
/// 在普通语句、表达式及类型中保留宏调用（macro call）和归属的属性（attribute）。
/// 宏词元树（token tree）中的文字作为原文读取。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_macros_and_signature_boundaries_follow_ast_roles() {
    let outline = parse_outline(concat!(
        "macro_rules! classic [ () => {}; ];\n",
        "pub macro define($e:expr) { $e }\n",
        "macro brace { () => {} }\n",
        "pkg::invoke! { mod ghost; }\n",
        "fn f<const N: usize>() where [u8; { 1 }]: Copy { #[cfg(any())] pkg::eval!(1); let _ = pkg::eval!(2); }\n",
        "type Produced = pkg::ty!();\n",
        "macro unfinished($e:expr)",
    ));
    let roots: Vec<_> = outline.roots().collect();
    assert_eq!(roots.len(), 7);
    assert!(roots[..3]
        .iter()
        .all(|node| matches!(node.kind(), OutlineNodeKind::MacroDefinition)));
    assert_eq!(
        original(&outline, roots[0].signature_span()),
        Some("macro_rules! classic")
    );
    assert_eq!(
        original(&outline, roots[0].body_span()),
        Some("[ () => {}; ]")
    );
    assert_eq!(
        original(&outline, roots[1].signature_span()),
        Some("pub macro define($e:expr)")
    );
    assert_eq!(original(&outline, roots[1].body_span()), Some("{ $e }"));
    assert_eq!(
        original(&outline, roots[2].body_span()),
        Some("{ () => {} }")
    );
    let OutlineNodeKind::MacroCall { path_span } = roots[3].kind() else {
        panic!("需要宏调用（macro call）")
    };
    assert_eq!(original(&outline, path_span), Some("pkg::invoke"));
    assert_eq!(
        original(&outline, roots[3].body_span()),
        Some("{ mod ghost; }")
    );
    assert!(roots[3].children().next().is_none());
    assert_eq!(
        original(&outline, roots[4].signature_span()),
        Some("fn f<const N: usize>() where [u8; { 1 }]: Copy")
    );
    assert_eq!(
        original(&outline, roots[4].body_span()),
        Some("{ #[cfg(any())] pkg::eval!(1); let _ = pkg::eval!(2); }")
    );
    let calls: Vec<_> = roots[4].children().collect();
    assert_eq!(calls.len(), 2);
    for (call, body) in calls.iter().zip(["(1)", "(2)"]) {
        let OutlineNodeKind::MacroCall { path_span } = call.kind() else {
            panic!("需要函数内宏调用")
        };
        assert_eq!(original(&outline, path_span), Some("pkg::eval"));
        assert_eq!(original(&outline, call.body_span()), Some(body));
    }
    let explicit: Vec<_> = calls[0]
        .attributes()
        .map(|span| original(&outline, Some(span)).unwrap())
        .collect();
    assert_eq!(explicit, ["#[cfg(any())]"]);
    assert!(calls[1].attributes().next().is_none());
    let parsed = outline.parse_syntax();
    let located = calls[0].syntax(&parsed).unwrap();
    assert_eq!(located.kind_name(), "MACRO_CALL");
    assert_eq!(original(&outline, located.span()), Some("pkg::eval!(1)"));
    let type_macro = roots[5].children().next().unwrap();
    assert!(matches!(
        type_macro.kind(),
        OutlineNodeKind::MacroCall { .. }
    ));
    assert_eq!(original(&outline, type_macro.span()), Some("pkg::ty!()"));
    assert_eq!(
        original(&outline, roots[6].signature_span()),
        Some("macro unfinished($e:expr)")
    );
    assert!(roots[6].body_span().is_none());
    assert!(!outline.diagnostics().is_empty());
}

// @trace 6
/// `FileOutline` 保留已识别的残缺模块和实现，区分缺失的字段与存在的原文证据。
/// 空文件和仅含闭合普通注释（ordinary comment）的夹具（fixture）中，条目数和诊断数均为零。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_error_recovery_keeps_known_parts_and_empty_outlines() {
    for raw in ["", "// 中文\r\n/* 普通注释 */"] {
        let outline = parse_outline(raw);
        assert!(outline.roots().next().is_none());
        assert!(outline.nodes().next().is_none());
        assert!(outline.attributes().next().is_none());
        assert!(outline.diagnostics().is_empty());
        assert_eq!(outline.source().text(), raw);
    }
    let unattached = parse_outline("#![allow(unused)]\n#[cfg(any())]");
    assert!(unattached.nodes().next().is_none());
    let file_attributes: Vec<_> = unattached
        .attributes()
        .map(|span| original(&unattached, Some(span)).unwrap())
        .collect();
    assert_eq!(file_attributes, ["#![allow(unused)]"]);

    let outline = parse_outline("mod ;\nimpl Trait for {}\nmod known\nmod open { fn usable() {}");
    let roots: Vec<_> = outline.roots().collect();
    assert_eq!(roots.len(), 4);
    assert!(matches!(roots[0].name(), OutlineName::Missing));
    assert!(matches!(
        roots[0].kind(),
        OutlineNodeKind::Module(ModuleForm::Incomplete)
    ));
    assert_eq!(original(&outline, roots[0].span()), Some("mod ;"));
    assert!(roots[0].body_span().is_none());
    let OutlineNodeKind::Impl {
        for_span,
        trait_span,
        self_type_span,
    } = roots[1].kind()
    else {
        panic!("需要残缺的特征实现（trait impl）");
    };
    assert_eq!(original(&outline, for_span), Some("for"));
    assert_eq!(original(&outline, trait_span), Some("Trait"));
    assert!(self_type_span.is_none());
    assert_eq!(declared_name(&outline, &roots[2]), Some("known"));
    assert!(matches!(
        roots[2].kind(),
        OutlineNodeKind::Module(ModuleForm::Incomplete)
    ));
    assert!(matches!(
        roots[3].kind(),
        OutlineNodeKind::Module(ModuleForm::Inline)
    ));
    assert_eq!(
        original(&outline, roots[3].body_span()),
        Some("{ fn usable() {}")
    );
    assert_eq!(
        declared_name(&outline, &roots[3].children().next().unwrap()),
        Some("usable")
    );
    assert!(!outline.diagnostics().is_empty());

    let braces = parse_outline("{ #![allow(unused)] mod nested; } mod sibling;");
    let roots: Vec<_> = braces.roots().collect();
    assert_eq!(roots.len(), 2);
    assert!(matches!(roots[0].kind(), OutlineNodeKind::Block));
    assert_eq!(
        original(&braces, roots[0].body_span()),
        Some("{ #![allow(unused)] mod nested; }")
    );
    let nested = roots[0].children().next().unwrap();
    assert_eq!(declared_name(&braces, &nested), Some("nested"));
    assert_eq!(nested.parent().unwrap().span(), roots[0].span());
    assert_eq!(declared_name(&braces, &roots[1]), Some("sibling"));
    assert_eq!(
        original(&braces, roots[0].attributes().next()),
        Some("#![allow(unused)]")
    );
    assert!(braces.attributes().next().is_none());
    assert!(braces
        .diagnostics()
        .iter()
        .any(|diagnostic| diagnostic.message() == "expected an item"));
    let parsed = braces.parse_syntax();
    let node = roots[0].syntax(&parsed).unwrap();
    assert_eq!(node.kind_name(), "ERROR");
    assert_eq!(node.span(), roots[0].span());
    assert_eq!(nested.syntax(&parsed).unwrap().kind_name(), "MODULE");

    let unclosed = parse_outline("{ mod inside;");
    let root = unclosed.roots().next().unwrap();
    assert!(matches!(root.kind(), OutlineNodeKind::Block));
    assert_eq!(original(&unclosed, root.body_span()), Some("{ mod inside;"));
    assert_eq!(
        declared_name(&unclosed, &root.children().next().unwrap()),
        Some("inside")
    );
    assert!(!unclosed.diagnostics().is_empty());
}

// @trace 7
/// `OutlineNode::syntax` 可借用同一原文的实际树，区分同名条目及同范围的祖先。
/// 验证同键不同原文、不同文件版本（file version）和不同 Rust 版本（edition）的错误顺序。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_syntax_lookup_returns_exact_nodes_and_checks_identity() {
    let raw = "mod entry; mod entry; fn call() { let _ = pkg::eval!(中文); }";
    let source = source_text(raw, VERSION);
    let parsed = ParsedFile::parse(Arc::clone(&source), RustEdition::Rust2021);
    let outline = FileOutline::from_parsed(&parsed);
    let rebuilt = outline.parse_syntax();
    assert!(std::ptr::eq(rebuilt.source(), parsed.source()));
    assert_eq!(rebuilt.key(), outline.key());
    let roots: Vec<_> = outline.roots().collect();
    assert_eq!(roots.len(), 3);
    let expected = [0, "mod entry; ".len() as u32];
    for (node, start) in roots[..2].iter().zip(expected) {
        assert_eq!(node.span().unwrap().start_byte(), start);
        let element = node.syntax(&parsed).expect("定位同名模块声明");
        assert_eq!(element.span(), node.span());
        assert_eq!(element.kind_name(), "MODULE");
    }
    let call = roots[2].children().next().unwrap();
    for target in [&parsed, &rebuilt] {
        let element = call.syntax(target).expect("定位宏调用");
        assert!(!element.is_token());
        assert_eq!(element.kind_name(), "MACRO_CALL");
        assert_eq!(element.span(), call.span());
        assert_eq!(original(&outline, element.span()), Some("pkg::eval!(中文)"));
        assert!(element
            .children()
            .any(|child| child.kind_name() == "TOKEN_TREE"));
    }

    let different_object = ParsedFile::parse(source_text(raw, VERSION), RustEdition::Rust2021);
    assert_eq!(
        call.syntax(&different_object).err(),
        Some(OutlineLinkError::SourceMismatch)
    );
    let different_version = FileVersion {
        revision: VERSION.revision + 1,
        ..VERSION
    };
    let new_revision =
        ParsedFile::parse(source_text(raw, different_version), RustEdition::Rust2021);
    let new_edition = ParsedFile::parse(source, RustEdition::Rust2018);
    for target in [&new_revision, &new_edition] {
        let expected = OutlineLinkError::ParseKeyMismatch {
            expected: outline.key(),
            actual: target.key(),
        };
        let actual = call.syntax(target).err().expect("不同解析键得到错误");
        assert_eq!(actual, expected);
        let rendered = actual.to_string();
        assert!(rendered.contains(&format!("{:?}", outline.key())));
        assert!(rendered.contains(&format!("{:?}", target.key())));
    }
    assert!(OutlineLinkError::SourceMismatch
        .to_string()
        .contains("源码文本"));
    assert!(OutlineLinkError::NodeUnavailable
        .to_string()
        .contains("语法节点"));

    // 此输入的模块节点与文件根范围相同。重建后仍须返回模块，且返回值只借用解析结果。
    let recovered_outline = parse_outline("mod open {");
    let recovered = recovered_outline.parse_syntax();
    let entry = recovered_outline.roots().next().unwrap();
    let element = entry.syntax(&recovered).unwrap();
    assert_eq!(element.span(), recovered.root().span());
    drop(recovered_outline);
    assert_eq!(element.kind_name(), "MODULE");
}
