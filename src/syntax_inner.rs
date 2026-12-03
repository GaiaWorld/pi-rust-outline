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

fn root_inner<'a>(source: &'a SourceText, tree: &Parse<SourceFile>) -> SyntaxElement<'a> {
    SyntaxElement {
        source,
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
    source: &'a SourceText,
    element: &ParserElement,
) -> impl Iterator<Item = SyntaxElement<'a>> {
    // 节点（node）的上游迭代器（iterator）逐个提供子元素。词元（token）对应空遍历。
    element
        .as_node()
        .map(ra_ap_syntax::SyntaxNode::children_with_tokens)
        .into_iter()
        .flatten()
        .map(move |element| SyntaxElement { source, element })
}
