use std::borrow::Cow;

use ra_ap_syntax::ast::{AnyString, IsString};
use ra_ap_syntax::{AstToken, SyntaxTreeBuilder, TextRange, TextSize, WalkEvent};

struct ParserInput<'a> {
    source: &'a SourceText,
    text: Cow<'a, str>,
    bom_bytes: usize,
    removed_crs: Vec<u32>,
    has_bare_cr: bool,
}

impl<'a> ParserInput<'a> {
    fn new(source: &'a SourceText) -> Self {
        let original = source.text();
        let text = original.strip_prefix('\u{feff}').unwrap_or(original);
        let mut normalized = None;
        let mut copied = 0;
        let mut removed_crs = Vec::new();
        let mut has_bare_cr = false;

        // Rust 的词法分析前处理只在原始输入识别 CRLF。连续的 CR CR LF 保留首个 CR。
        for (offset, _) in text.match_indices('\r') {
            if text.as_bytes().get(offset + 1) != Some(&b'\n') {
                has_bare_cr = true;
                continue;
            }
            let output = normalized.get_or_insert_with(|| String::with_capacity(text.len()));
            output.push_str(&text[copied..offset]);
            // 归一化只会缩短已经过 u32 字节上限校验的原文。
            removed_crs.push(output.len() as u32);
            output.push('\n');
            copied = offset + 2;
        }

        let normalized = match normalized {
            Some(mut output) => {
                output.push_str(&text[copied..]);
                Cow::Owned(output)
            }
            None => Cow::Borrowed(text),
        };
        Self {
            source,
            text: normalized,
            bom_bytes: original.len() - text.len(),
            removed_crs,
            has_bare_cr,
        }
    }

    fn span(&self, range: TextRange) -> Option<SourceSpan> {
        // 起点正好在换行处时，原始范围从 CR 开始。只有越过此换行的端点加一。
        let original = |offset: u32| {
            let removed = self.removed_crs.partition_point(|&at| at < offset);
            offset.checked_add((self.bom_bytes + removed) as u32)
        };
        self.source.span(original(range.start().into())?, original(range.end().into())?)
    }

    fn restore_tree(&self, root: SyntaxNode) -> Option<Parse<SourceFile>> {
        let original = self.source.text();
        let mut builder = SyntaxTreeBuilder::default();
        let mut cursor = self.bom_bytes;
        let mut breaks = self.removed_crs.iter().copied().peekable();
        let mut removed_bytes = 0;
        for event in root.preorder_with_tokens() {
            match event {
                WalkEvent::Enter(ParserElement::Node(node)) => {
                    builder.start_node(node.kind());
                    if self.bom_bytes != 0 && node.kind() == SyntaxKind::SOURCE_FILE {
                        // BOM 只在根部保留原始字节，按空白词元（whitespace token）遍历。
                        builder.token(SyntaxKind::WHITESPACE, original.get(..self.bom_bytes)?);
                    }
                }
                WalkEvent::Enter(ParserElement::Token(token)) => {
                    let end = u32::from(token.text_range().end());
                    while breaks.next_if(|&at| at < end).is_some() {
                        removed_bytes += 1;
                    }
                    let mut original_end = (end as usize).checked_add(self.bom_bytes + removed_bytes)?;
                    let kind = token.kind();
                    let line_comment = matches!(
                        kind,
                        SyntaxKind::COMMENT | SyntaxKind::INNER_DOC_COMMENT | SyntaxKind::OUTER_DOC_COMMENT
                    ) && token.text().starts_with("//");
                    // 行注释和解释器声明（shebang）的原始范围包含 LF 之前的 CR。
                    if (line_comment || kind == SyntaxKind::SHEBANG)
                        && original.as_bytes().get(original_end..)?.starts_with(b"\r\n")
                    {
                        original_end += 1;
                    }
                    builder.token(kind, original.get(cursor..original_end)?);
                    cursor = original_end;
                }
                WalkEvent::Leave(ParserElement::Node(_)) => builder.finish_node(),
                WalkEvent::Leave(ParserElement::Token(_)) => {}
            }
        }
        if cursor != original.len() {
            return None;
        }
        builder.finish().cast()
    }

    fn collect_raw_literal_diagnostics(
        &self,
        root: &SyntaxNode,
        diagnostics: &mut Vec<SyntaxDiagnostic>,
    ) {
        // 固定的 ra_ap_syntax 跳过原始字符串字面量的转义校验。仅检查归一化后
        // 仍存在于这些词元内的裸回车（bare CR），使 CR CR LF 仍保留真实错误。
        for element in root.descendants_with_tokens() {
            let Some(literal) = element.into_token().and_then(AnyString::cast) else {
                continue;
            };
            if !literal.is_raw() {
                continue;
            }
            let start = literal.syntax().text_range().start();
            for (offset, _) in literal.text().match_indices('\r') {
                let range = TextRange::at(start + TextSize::from(offset as u32), 1.into());
                diagnostics.push(SyntaxDiagnostic {
                    message: "原始字符串字面量含有裸回车（bare CR）".into(),
                    span: self.span(range),
                });
            }
        }
    }
}

fn parse_inner(
    source: &SourceText,
    edition: RustEdition,
) -> (Parse<SourceFile>, Vec<SyntaxDiagnostic>) {
    let edition = match edition {
        RustEdition::Rust2015 => ra_ap_syntax::Edition::Edition2015,
        RustEdition::Rust2018 => ra_ap_syntax::Edition::Edition2018,
        RustEdition::Rust2021 => ra_ap_syntax::Edition::Edition2021,
        RustEdition::Rust2024 => ra_ap_syntax::Edition::Edition2024,
    };
    let input = ParserInput::new(source);
    let parsed = SourceFile::parse(&input.text, edition);
    let mut diagnostics = parsed
        .errors()
        .into_iter()
        .map(|error| SyntaxDiagnostic {
            message: error.to_string(),
            span: input.span(error.range()),
        })
        .collect();

    let needs_restoration = input.bom_bytes != 0 || !input.removed_crs.is_empty();
    if !needs_restoration && !input.has_bare_cr {
        return (parsed, diagnostics);
    }

    let root = parsed.syntax_node();
    if input.has_bare_cr {
        input.collect_raw_literal_diagnostics(&root, &mut diagnostics);
    }
    if !needs_restoration {
        return (parsed, diagnostics);
    }

    let tree = input.restore_tree(root).unwrap_or_else(|| {
        // 位置映射失效时交付仍可读取的原始树，并报告无法恢复精确结构。
        diagnostics.push(SyntaxDiagnostic {
            message: "无法将解析后的语法树映射回原始源码字节".into(),
            span: None,
        });
        SourceFile::parse(source.text(), edition)
    });
    (tree, diagnostics)
}

fn root_inner<'a>(parsed: &'a ParsedFile, tree: &Parse<SourceFile>) -> SyntaxElement<'a> {
    SyntaxElement {
        parsed,
        element: ParserElement::Node(tree.syntax_node()),
    }
}

fn is_token_inner(element: &ParserElement) -> bool {
    matches!(element, ParserElement::Token(_))
}

fn kind_name_inner(element: &ParserElement) -> String {
    format!("{:?}", element.kind())
}

fn span_inner(source: &SourceText, element: &ParserElement) -> Option<SourceSpan> {
    let range = element.text_range();
    source.span(u32::from(range.start()), u32::from(range.end()))
}

fn children_inner<'a>(
    parsed: &'a ParsedFile,
    element: &ParserElement,
) -> impl Iterator<Item = SyntaxElement<'a>> {
    // 节点（node）的上游迭代器（iterator）逐个提供子元素。词元（token）对应空遍历。
    element
        .as_node()
        .map(ra_ap_syntax::SyntaxNode::children_with_tokens)
        .into_iter()
        .flatten()
        .map(move |element| SyntaxElement { parsed, element })
}

fn shared_input_inner(
    source: &Arc<SourceText>,
    tree: &Parse<SourceFile>,
) -> (Arc<SourceText>, SourceFile) {
    (Arc::clone(source), tree.tree())
}

fn syntax_location_inner(source: &SourceText, node: &SyntaxNode) -> Option<SyntaxLocation> {
    let range = node.text_range();
    Some(SyntaxLocation {
        span: source.span(range.start().into(), range.end().into())?,
        depth: node.ancestors().skip(1).count(),
        kind: node.kind(),
    })
}

fn walk_elements_inner<'a>(
    root: SyntaxElement<'a>,
) -> impl Iterator<Item = (usize, SyntaxElement<'a>)> + 'a {
    let parsed = root.parsed;
    let mut walk = root.element.as_node().map(SyntaxNode::preorder_with_tokens);
    let mut token = if walk.is_none() { Some(root) } else { None };
    // 进入事件先报告当前位置的深度（depth），退出事件恢复到父节点。
    let mut depth = 0;
    std::iter::from_fn(move || {
        let Some(walk) = walk.as_mut() else {
            return token.take().map(|element| (0, element));
        };
        loop {
            match walk.next()? {
                ra_ap_syntax::WalkEvent::Enter(element) => {
                    let level = depth;
                    depth += 1;
                    return Some((level, SyntaxElement { parsed, element }));
                }
                ra_ap_syntax::WalkEvent::Leave(_) => depth -= 1,
            }
        }
    })
}

fn element_location_inner(source: &SourceText, element: &ParserElement) -> Option<SyntaxLocation> {
    syntax_location_inner(source, element.as_node()?)
}

fn outline_input_inner(
    source: &Arc<SourceText>,
    tree: &Parse<SourceFile>,
    diagnostics: &[SyntaxDiagnostic],
) -> (Arc<SourceText>, SourceFile, Vec<SyntaxDiagnostic>) {
    // 共享原文和同一具体语法树（CST）。单文件大纲（file outline）独立持有同次语法诊断
    // （syntax diagnostic），逐个复制已收集的消息和位置，避免再次执行树验证（tree validation）。
    let diagnostics = diagnostics
        .iter()
        .map(|diagnostic| SyntaxDiagnostic {
            message: diagnostic.message.clone(),
            span: diagnostic.span,
        })
        .collect();
    (Arc::clone(source), tree.tree(), diagnostics)
}

fn node_at_inner<'a>(
    parsed: &'a ParsedFile,
    tree: &Parse<SourceFile>,
    span: SourceSpan,
    depth: usize,
    kind: ra_ap_syntax::SyntaxKind,
) -> Option<SyntaxElement<'a>> {
    if span.start_byte() == span.end_byte() {
        return None;
    }
    parsed.source().slice(span)?;
    let range = ra_ap_syntax::TextRange::new(span.start_byte().into(), span.end_byte().into());
    let mut node = tree.syntax_node();
    if !node.text_range().contains_range(range) {
        return None;
    }

    // Rowan 的范围二分查找（binary search）在每层选取包含整段非空位置的子项。
    // 同一范围可同时属于祖先及后代，须到指定层级再核对语法种类（syntax kind）。
    for _ in 0..depth {
        node = node.child_or_token_at_range(range)?.into_node()?;
    }
    (node.kind() == kind && node.text_range() == range).then_some(SyntaxElement {
        parsed,
        element: ParserElement::Node(node),
    })
}
