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

fn outline_input_inner(
    _source: &Arc<SourceText>,
    _tree: &Parse<SourceFile>,
    _diagnostics: &[SyntaxDiagnostic],
) -> (Arc<SourceText>, SourceFile, Vec<SyntaxDiagnostic>) {
    todo!(
        "目标　为 ParsedFile::outline_input 交出同一次解析的声明提取输入。
前提　source、tree 和 diagnostics 均由同一个 ParsedFile 持有。
行为　共享 Arc 原文，调用 Parse::tree 取得同一底层树的带类型根。按已有顺序复制诊断消息及可用位置。
边界　保持输入的解析结果，复制量随诊断内容增长。
验证　通过 FileOutline::from_parsed 核对同源原文、原诊断顺序和释放 ParsedFile 后的独立读取。"
    )
}

fn node_at_inner<'a>(
    _source: &'a SourceText,
    _tree: &Parse<SourceFile>,
    _span: SourceSpan,
    _depth: usize,
    _kind: ra_ap_syntax::SyntaxKind,
) -> Option<SyntaxElement<'a>> {
    todo!(
        "目标　为 ParsedFile::node_at 读取已提供位置和层级的确切节点。
前提　调用方核对解析键（parse key）和共享源码文本（source text）的对象身份。depth 按具体语法树（CST）的根为零。
行为　以 SourceText 校验文件版本（file version）及非空范围，逐层沿用固定版 Rowan 的范围二分查找（binary search）选取包含目标的直接节点。到达指定层级后比较完整范围和种类。
边界　范围无效、路径不可达或节点不匹配均返回 None。成功的 SyntaxElement 借用 source。
验证　从 OutlineNode::syntax 核对同范围的祖孙节点、错误恢复节点及范围不可确认时的结果。"
    )
}
