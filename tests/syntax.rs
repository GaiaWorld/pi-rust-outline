//! 通过公开接口（API）核对单文件解析（single-file parsing）、原文字节和诊断。
//! 原生测试（native tests）由 Cargo 运行。浏览器专用工作线程（Dedicated Web Worker）
//! 通过 WebAssembly（Wasm）入口运行同一组断言，夹具（fixture）在内存中构造。

#![cfg(feature = "syntax")]

use std::sync::Arc;

use pi_rust_outline::outline::FileOutline;
use pi_rust_outline::source::{FileInput, FileVersion, SourceSpan, SourceText};
use pi_rust_outline::syntax::{ParseKey, ParsedFile, RustEdition, SyntaxElement};

/// 经源码输入和公开解析入口构造同一文件版本（file version）的结果。
fn parse_text(version: FileVersion, raw: &str, edition: RustEdition) -> ParsedFile {
    let text = SourceText::from_bytes(version, raw.as_bytes().to_vec(), raw.len() as u32).unwrap();
    ParsedFile::parse(Arc::new(text), edition)
}

/// 通过 `root` 和 `children` 记录元素的顺序、层级、种类及有效范围，供两份结果逐项比对。
fn tree_elements(file: &ParsedFile) -> Vec<(usize, bool, String, SourceSpan)> {
    /// 在先序记录中加入深度（depth），区分原文位置相同但父子关系不同的元素。
    fn visit(
        element: SyntaxElement<'_>,
        depth: usize,
        elements: &mut Vec<(usize, bool, String, SourceSpan)>,
    ) {
        let is_token = element.is_token();
        let span = element.span().expect("语法元素的原始位置有效");
        elements.push((depth, is_token, element.kind_name(), span));
        if is_token {
            assert!(element.children().next().is_none());
            return;
        }
        for child in element.children() {
            visit(child, depth + 1, elements);
        }
    }

    let mut elements = Vec::new();
    visit(file.root(), 0, &mut elements);
    elements
}

// @trace 1
/// `ParsedFile::root` 为空文件提供有效的零宽根。只含普通注释（ordinary comment）
/// 的文件也保留可读词元（token），两种情况的 `diagnostics` 均为空。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_empty_and_comment_only_files_keep_readable_roots() {
    let version = FileVersion {
        file_id: 1,
        revision: 0,
    };
    let empty = parse_text(version, "", RustEdition::Rust2021);
    let root = empty.root();
    assert!(!root.is_token());
    assert_eq!(root.kind_name(), "SOURCE_FILE");
    assert_eq!(root.span(), empty.source().span(0, 0));
    assert!(root.span().is_some());
    assert!(root.children().next().is_none());
    assert!(empty.diagnostics().is_empty());

    let version = FileVersion {
        file_id: 2,
        revision: 0,
    };
    let text = "// 中";
    let file = parse_text(version, text, RustEdition::Rust2021);
    let elements = tree_elements(&file);
    let span = file.source().span(0, text.len() as u32).unwrap();
    assert_eq!(
        elements,
        [
            (0, false, "SOURCE_FILE".into(), span),
            (1, true, "COMMENT".into(), span)
        ]
    );
    assert_eq!(file.source().slice(span), Some(text));
    assert!(file.diagnostics().is_empty());
}

// @trace 2
/// 用 `SourceText::slice` 回放具体语法树（CST）的有序叶子词元（leaf token）。
/// 对所有字节切分点和两种声明长度（declared length），比较完整树与诊断，覆盖中文、BOM、CRLF、
/// 解释器声明（shebang）及可恢复语法错误。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_complete_and_chunked_parse_preserve_original_tree() {
    let texts = [
        "\u{feff}// 中\r\nfn broken() { let _ =; }\r\nfn after() {}\r\n",
        "#!/usr/bin/env rust-script\r\n//! 说明\r\nfn script() {}\r\n",
    ];
    for (index, raw) in texts.into_iter().enumerate() {
        let version = FileVersion {
            file_id: index as u64,
            revision: 0,
        };
        let bytes = raw.as_bytes();
        let length = bytes.len() as u32;
        let complete = parse_text(version, raw, RustEdition::Rust2021);
        let elements = tree_elements(&complete);
        let mut reconstructed = String::new();
        for (_, is_token, _, span) in &elements {
            let text = complete.source().slice(*span).expect("位置属于本次原文");
            if *is_token {
                assert_eq!(span.start_byte() as usize, reconstructed.len());
                reconstructed.push_str(text);
            }
        }
        assert_eq!(complete.source().text().as_bytes(), bytes);
        assert_eq!(complete.root().span(), complete.source().span(0, length));
        assert_eq!(reconstructed.as_bytes(), bytes);
        assert!(elements
            .iter()
            .any(|(_, token, kind, _)| *token && kind == "WHITESPACE"));
        if index == 0 {
            assert!(!complete.diagnostics().is_empty());
        } else {
            assert!(elements
                .iter()
                .any(|(_, token, kind, _)| *token && kind == "SHEBANG"));
            assert!(complete.diagnostics().is_empty());
        }
        for declared_length in [Some(length), None] {
            for split in 0..=bytes.len() {
                let mut input = FileInput::begin(version, declared_length, length).unwrap();
                assert_eq!(input.push_chunk(0, &bytes[..split]), Ok(split as u32));
                assert_eq!(input.push_chunk(split as u32, &bytes[split..]), Ok(length));
                let chunked =
                    ParsedFile::parse(Arc::new(input.finish().unwrap()), RustEdition::Rust2021);
                assert_eq!(chunked.key(), complete.key());
                assert_eq!(chunked.source().text(), raw);
                assert_eq!(tree_elements(&chunked), elements);
                assert_eq!(chunked.diagnostics().len(), complete.diagnostics().len());
                for (chunked, complete) in chunked.diagnostics().iter().zip(complete.diagnostics())
                {
                    assert_eq!(
                        (chunked.message(), chunked.span()),
                        (complete.message(), complete.span())
                    );
                }
            }
        }
    }
}

// @trace 3
/// `ParsedFile::parse` 处理残缺语句时同时交付可遍历的声明和 `SyntaxDiagnostic`。
/// 核对两项函数在源码中的顺序、缺失表达式的精确位置和重复读取的借用。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_recovery_keeps_declarations_and_exact_diagnostic() {
    let version = FileVersion {
        file_id: 3,
        revision: 0,
    };
    let raw = "fn broken() { let _ =; }\r\nfn after() {}\r\n";
    let file = parse_text(version, raw, RustEdition::Rust2021);
    let root = file.root();
    let functions: Vec<_> = root
        .children()
        .filter(|element| !element.is_token() && element.kind_name() == "FN")
        .map(|element| file.source().slice(element.span().unwrap()).unwrap())
        .collect();
    assert_eq!(functions, ["fn broken() { let _ =; }", "fn after() {}"]);
    let error_byte = raw.find(';').unwrap() as u32;
    let expected_span = file.source().span(error_byte, error_byte).unwrap();
    let diagnostics = file.diagnostics();
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(diagnostics[0].message(), "expected expression");
    assert_eq!(diagnostics[0].span(), Some(expected_span));
    assert_eq!(diagnostics[1].message(), "expected SEMICOLON");
    assert_eq!(
        diagnostics[1].span(),
        file.source().span(error_byte + 1, error_byte + 1)
    );
    assert!(std::ptr::eq(diagnostics, file.diagnostics()));
}

// @trace 4
/// `ParsedFile::diagnostics` 保留同次词法（lexical）和树验证（tree validation）的消息及顺序。
/// 未闭合的块注释（block comment）仍以完整词元（token）保存原文。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_lexical_and_tree_diagnostics_keep_original_order() {
    let version = FileVersion {
        file_id: 4,
        revision: 0,
    };
    let raw = "const C: char = ''; /* 未闭合";
    let file = parse_text(version, raw, RustEdition::Rust2021);
    let comment_byte = raw.find("/*").unwrap() as u32;
    let char_byte = raw.find("''").unwrap() as u32;
    let comment_span = file.source().span(comment_byte, raw.len() as u32).unwrap();
    let diagnostics: Vec<_> = file
        .diagnostics()
        .iter()
        .map(|error| (error.message(), error.span()))
        .collect();
    assert_eq!(
        diagnostics,
        [
            (
                "empty character literal",
                file.source().span(char_byte, char_byte + 2)
            ),
            (
                "Missing trailing `*/` symbols to terminate the block comment",
                Some(comment_span)
            ),
            (
                "Literal must not be empty",
                file.source().span(char_byte + 1, char_byte + 1)
            ),
        ]
    );
    assert!(tree_elements(&file)
        .iter()
        .any(|(_, token, kind, span)| *token && kind == "COMMENT" && *span == comment_span));
    assert_eq!(file.source().slice(comment_span), Some("/* 未闭合"));
}

// @trace 5
/// `SyntaxDiagnostic::span` 保留原始字节坐标中的零宽位置（zero-width range）。
/// 尾部注释（comment）存在时，位置仍指向缺少分隔符的原始位置。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_eof_diagnostic_keeps_zero_width_position() {
    let texts = ["fn eof() {", "fn eof() { \r\n// 尾注\r\n"];
    for (index, raw) in texts.into_iter().enumerate() {
        let version = FileVersion {
            file_id: 5,
            revision: index as u64,
        };
        let file = parse_text(version, raw, RustEdition::Rust2021);
        let expected = file.source().span(10, 10).unwrap();
        assert_eq!(file.diagnostics().len(), 1);
        assert!(!file.diagnostics()[0].message().is_empty());
        assert_eq!(file.diagnostics()[0].span(), Some(expected));
        assert_eq!(file.source().slice(expected), Some(""));
    }
}

// @trace 6
/// `ParsedFile::key` 组合文件版本（file version）和 Rust 版本（edition）。
/// 从同一共享的源码文本（source text）得到不同的解析结果，释放一份后原结果仍可读取。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_edition_and_file_version_keep_results_independent() {
    let legacy_version = FileVersion {
        file_id: 7,
        revision: 0,
    };
    let legacy = "fn async() {}";
    let legacy_2015 = parse_text(legacy_version, legacy, RustEdition::Rust2015);
    let legacy_2018 = parse_text(legacy_version, legacy, RustEdition::Rust2018);
    assert!(legacy_2015.diagnostics().is_empty());
    assert!(!legacy_2018.diagnostics().is_empty());

    // 固定版上游对 k# 前缀在 2018 和 2021 使用不同词法（lexical）分支。
    let prefix_version = FileVersion {
        file_id: 8,
        revision: 0,
    };
    let prefix = "fn one() { let _ = k#unknown_edition_keyword; }";
    let prefix_2018 = parse_text(prefix_version, prefix, RustEdition::Rust2018);
    let prefix_2021 = parse_text(prefix_version, prefix, RustEdition::Rust2021);
    let is_forced_keyword_error = |diagnostic: &pi_rust_outline::syntax::SyntaxDiagnostic| {
        diagnostic.message() == "invalid forced keyword"
    };
    assert!(!prefix_2018
        .diagnostics()
        .iter()
        .any(is_forced_keyword_error));
    assert!(prefix_2021
        .diagnostics()
        .iter()
        .any(is_forced_keyword_error));

    let version = FileVersion {
        file_id: 6,
        revision: 0,
    };
    let source = Arc::new(SourceText::from_bytes(version, b"fn gen() {}".to_vec(), 11).unwrap());
    let old = ParsedFile::parse(Arc::clone(&source), RustEdition::Rust2021);
    let alternative = ParsedFile::parse(Arc::clone(&source), RustEdition::Rust2024);
    assert_eq!(
        old.key(),
        ParseKey {
            version,
            edition: RustEdition::Rust2021
        }
    );
    assert_eq!(
        alternative.key(),
        ParseKey {
            version,
            edition: RustEdition::Rust2024
        }
    );
    assert!(std::ptr::eq(old.source(), alternative.source()));
    assert!(std::ptr::eq(old.source(), source.as_ref()));
    assert!(old.diagnostics().is_empty());
    let position = source.span(3, 3).unwrap();
    assert!(alternative
        .diagnostics()
        .iter()
        .any(|diagnostic| diagnostic.span() == Some(position)));

    let old_root = old.root().span().unwrap();
    let old_elements = tree_elements(&old);
    let newer_version = FileVersion {
        file_id: 6,
        revision: 1,
    };
    let newer = parse_text(newer_version, "fn one() {}", RustEdition::Rust2021);
    assert_eq!(
        newer.key(),
        ParseKey {
            version: newer_version,
            edition: RustEdition::Rust2021
        }
    );
    assert_eq!(newer.source().slice(old_root), None);
    drop(alternative);
    assert_eq!(Arc::strong_count(&source), 2);
    assert_eq!(tree_elements(&old), old_elements);
    assert_eq!(old.source().slice(old_root), Some("fn gen() {}"));
    assert_eq!(
        newer.source().slice(newer.root().span().unwrap()),
        Some("fn one() {}")
    );
    assert!(old.diagnostics().is_empty());
    assert!(newer.diagnostics().is_empty());
}

// @trace 7
/// `ParsedFile::parse` 先按 Rust 规则处理文件开头和换行（line ending），再建立
/// 具体语法树（CST）。原文词元、注释和诊断仍采用原始 UTF-8 的字节位置。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_bom_and_crlf_preserve_the_original_source() {
    let version = FileVersion { file_id: 12, revision: 0 };
    let raw = concat!(
        "\u{feff}#!/usr/bin/env rust-script\r\n//! 着色器\r\n",
        "/// 函数说明\r\nfn shader() {\r\n",
        "    let vs = \"中\r\n着色器\";\n",
        "    let fs = \"a\\\r\n b\";\r\n",
        "    let bytes = b\"a\r\nb\";\r\n",
        "    let c_string = c\"a\r\nb\";\r\n",
        "    let raw = r#\"a\r\nb\"#;\r\n}\r\n",
    );
    let parsed = parse_text(version, raw, RustEdition::Rust2024);
    assert!(parsed.diagnostics().is_empty());
    assert_eq!(parsed.root().span(), parsed.source().span(0, raw.len() as u32));
    let mut restored = String::new();
    let mut saw_shebang = false;
    for (_, token, kind, span) in tree_elements(&parsed) {
        if token {
            assert_eq!(span.start_byte() as usize, restored.len());
            let text = parsed.source().slice(span).unwrap();
            if kind == "SHEBANG" {
                assert_eq!(text, "#!/usr/bin/env rust-script\r\n");
                assert_eq!(span.start_byte(), 3);
                saw_shebang = true;
            }
            restored.push_str(text);
        }
    }
    assert!(saw_shebang);
    assert_eq!(restored, raw);

    let outline = FileOutline::from_parsed(&parsed);
    assert!(outline.diagnostics().is_empty());
    let function = outline.roots().next().unwrap();
    let comment = function.comments().next().unwrap();
    assert_eq!(comment.raw(), "/// 函数说明\r");
    assert_eq!(comment.body(), " 函数说明");

    let version_without_bom = FileVersion { file_id: 22, revision: 0 };
    let (_, body) = raw.split_once("\r\n").unwrap();
    let plain = parse_text(version_without_bom, body, RustEdition::Rust2024);
    assert!(plain.diagnostics().is_empty());
    assert_eq!(plain.source().text(), body);

    let len = raw.len() as u32;
    let position_in_crlf = raw.find('\r').unwrap() + 1;
    for split in [1, 2, position_in_crlf] {
        let mut input = FileInput::begin(version, Some(len), len).unwrap();
        input.push_chunk(0, &raw.as_bytes()[..split]).unwrap();
        input.push_chunk(split as u32, &raw.as_bytes()[split..]).unwrap();
        let chunked = ParsedFile::parse(Arc::new(input.finish().unwrap()), RustEdition::Rust2024);
        assert!(chunked.diagnostics().is_empty());
        assert_eq!(tree_elements(&chunked), tree_elements(&parsed));
    }
}

// @trace 8
/// `ParsedFile::parse` 的归一化（normalization）只移除文件首个 BOM。
/// 首个 BOM 以外的字符按 Rust 语法处理。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_only_a_leading_bom_is_removed_from_parser_input() {
    let version = FileVersion { file_id: 13, revision: 0 };
    let bom = parse_text(version, "\u{feff}", RustEdition::Rust2024);
    assert!(bom.diagnostics().is_empty());
    let root = bom.root().span().unwrap();
    assert_eq!(bom.source().slice(root), Some("\u{feff}"));

    let version = FileVersion { file_id: 14, revision: 0 };
    let double = parse_text(version, "\u{feff}\u{feff}fn f() {}", RustEdition::Rust2024);
    assert_eq!(double.diagnostics().len(), 1);
    assert_eq!(double.diagnostics()[0].span(), double.source().span(3, 3));

    let version = FileVersion { file_id: 15, revision: 0 };
    let raw = "const TEXT: &str = \"\u{feff}\";";
    let inside = parse_text(version, raw, RustEdition::Rust2024);
    assert!(inside.diagnostics().is_empty());
    assert!(tree_elements(&inside).iter().any(|(_, token, _, span)| {
        *token && inside.source().slice(*span) == Some("\"\u{feff}\"")
    }));
}

// @trace 9
/// `ParsedFile::parse` 对成对 CRLF 只处理一次，保留真正的裸回车（bare CR）、
/// 转义错误及零宽位置。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_crlf_normalization_preserves_genuine_errors() {
    let version = FileVersion { file_id: 16, revision: 0 };
    let raw = "\u{feff}const TEXT: &str = \"中\r\r\nzzz\";\r\n";
    let parsed = parse_text(version, raw, RustEdition::Rust2024);
    let position = raw.find('\r').unwrap() as u32;
    assert_eq!(parsed.diagnostics().len(), 1);
    assert_eq!(parsed.diagnostics()[0].span(), parsed.source().span(position, position));

    let version = FileVersion { file_id: 17, revision: 0 };
    let raw = "\u{feff}const TEXT: &str = \"中\r\n\\q\";\r\n";
    let parsed = parse_text(version, raw, RustEdition::Rust2024);
    let position = raw.find("\\q").unwrap() as u32;
    assert!(parsed.diagnostics().iter().any(|diagnostic| {
        diagnostic.message().contains("Invalid escape")
            && diagnostic.span() == parsed.source().span(position, position)
    }));
    assert!(parsed.diagnostics().iter().all(|diagnostic| !diagnostic.message().contains('\r')));

    let version = FileVersion { file_id: 18, revision: 0 };
    let raw = "\u{feff}fn earlier() {}\r\nfn 未闭合(\r\n";
    let parsed = parse_text(version, raw, RustEdition::Rust2024);
    let position = raw.rfind('\r').unwrap() as u32;
    assert_eq!(parsed.diagnostics().len(), 2);
    assert!(parsed.diagnostics().iter().all(|diagnostic| {
        diagnostic.span() == parsed.source().span(position, position)
    }));
}

// @trace 10
/// `ParsedFile::parse` 报告原始字面量（raw literal）中实际保留的裸回车（bare CR）。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_bare_cr_in_raw_literals_is_reported() {
    let prefixes = ["r#\"", "br#\"", "cr#\""];
    for (index, prefix) in prefixes.into_iter().enumerate() {
        let version = FileVersion { file_id: 19 + index as u64, revision: 0 };
        for (revision, ending) in ["\r", "\r\r\n"].into_iter().enumerate() {
            let raw = format!("fn example() {{ let _ = {prefix}a{ending}b\"#; }}");
            let version = FileVersion { revision: revision as u64, ..version };
            let parsed = parse_text(version, &raw, RustEdition::Rust2024);
            let position = raw.find('\r').unwrap() as u32;
            assert_eq!(parsed.diagnostics().len(), 1, "{raw:?}");
            assert_eq!(parsed.diagnostics()[0].span(), parsed.source().span(position, position + 1));
        }
    }
}

/// 在浏览器专用工作线程（Dedicated Web Worker）中执行同一组公开接口（API）断言。
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn run_syntax_tests() -> u32 {
    let cases = [
        test_empty_and_comment_only_files_keep_readable_roots as fn(),
        test_complete_and_chunked_parse_preserve_original_tree,
        test_recovery_keeps_declarations_and_exact_diagnostic,
        test_lexical_and_tree_diagnostics_keep_original_order,
        test_eof_diagnostic_keeps_zero_width_position,
        test_edition_and_file_version_keep_results_independent,
        test_bom_and_crlf_preserve_the_original_source,
        test_only_a_leading_bom_is_removed_from_parser_input,
        test_crlf_normalization_preserves_genuine_errors,
        test_bare_cr_in_raw_literals_is_reported,
    ];
    for case in &cases {
        case();
    }
    cases.len() as u32
}
