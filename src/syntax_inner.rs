fn parse_inner(text: &str, edition: RustEdition) -> Parse<SourceFile> {
    let edition = match edition {
        RustEdition::Rust2015 => ra_ap_syntax::Edition::Edition2015,
        RustEdition::Rust2018 => ra_ap_syntax::Edition::Edition2018,
        RustEdition::Rust2021 => ra_ap_syntax::Edition::Edition2021,
        RustEdition::Rust2024 => ra_ap_syntax::Edition::Edition2024,
    };
    // 直接借用原文，确保树与源码位置（source span）采用同一字节坐标。
    SourceFile::parse(text, edition)
}

fn collect_diagnostics_inner(
    source: &SourceText,
    tree: &Parse<SourceFile>,
) -> Vec<SyntaxDiagnostic> {
    // errors() 同时执行树验证（tree validation）。收存同次的顺序、消息及位置。
    tree.errors()
        .into_iter()
        .map(|error| {
            let range = error.range();
            SyntaxDiagnostic {
                message: error.to_string(),
                span: source.span(u32::from(range.start()), u32::from(range.end())),
            }
        })
        .collect()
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
