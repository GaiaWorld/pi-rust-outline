fn parse_inner(_text: &str, _edition: RustEdition) -> Parse<SourceFile> {
    todo!(
        "目标　从 ParsedFile::parse 借用的原始 UTF-8 建立一份完整的文件树。
前提　原文通过 SourceText 校验，构建具备 no_salsa_async_drops 和上游追踪关闭条件。
行为　将四个 RustEdition 变体映射到 ra_ap_syntax::Edition 的同年份变体，调用 SourceFile::parse 一次。
边界　直接传入原文并保留含可恢复错误的结果。诊断由后续 collect_diagnostics 收集。
验证　从 ParsedFile::parse 比较空文件、残缺文件和 Rust 2021 与 2024 下的 fn gen() {{}}。"
    )
}

fn collect_diagnostics_inner(
    _source: &SourceText,
    _tree: &Parse<SourceFile>,
) -> Vec<SyntaxDiagnostic> {
    todo!(
        "目标　在结果交出前保存同次解析的语法诊断（syntax diagnostic）。
前提　tree 与 source 对应同一份原始字节。
行为　调用一次 Parse::errors，按返回顺序取每项消息和原始范围。将端点交给 SourceText::span 校验。
边界　零宽位置保留。位置未通过校验时保存 None，消息原样保存。没有诊断时使用空 Vec。
验证　从 ParsedFile::diagnostics 核对残缺语句、文件尾的零宽错误、空诊断及重复读取。"
    )
}

fn root_inner<'a>(_source: &'a SourceText, _tree: &Parse<SourceFile>) -> SyntaxElement<'a> {
    todo!(
        "目标　用同次源码文本（source text）与文件根节点（root node）创建只读语法元素。
行为　通过 Parse::syntax_node 取得原有文件根，包装为节点（node），借用 source。
验证　从 ParsedFile::root 核对空文件根、非空文件根及原始字节范围。"
    )
}

fn is_token_inner(_element: &ParserElement) -> bool {
    todo!(
        "目标　区分语法元素（syntax element）的节点（node）和词元（token）。
行为　上游词元返回 true，节点返回 false。
验证　从 SyntaxElement::is_token 核对文件根、节点和包含空白的词元。"
    )
}

fn kind_name_inner(_element: &ParserElement) -> String {
    todo!(
        "目标　提供上游语法种类名称（syntax kind name）。
行为　将 element.kind() 格式化为当前固定解析器的 Debug 符号名称。
验证　从 SyntaxElement::kind_name 观察文件根、函数节点、空白词元与注释词元的名称。"
    )
}

fn span_inner(_source: &SourceText, _element: &ParserElement) -> Option<SourceSpan> {
    todo!(
        "目标　在同次原文上验证语法元素（syntax element）的原始字节范围。
行为　读取上游 text_range，将两个端点交给 SourceText::span。合法时返回位置，否则返回 None。
验证　从 SyntaxElement::span 核对中文词元、整文件根和空文件根，再通过 SourceText::slice 读回原文。"
    )
}

fn children_inner<'a>(
    _source: &'a SourceText,
    _element: &ParserElement,
) -> impl Iterator<Item = SyntaxElement<'a>> {
    let pending_children: fn() -> std::iter::Once<SyntaxElement<'a>> = || {
        todo!(
            "目标　让 SyntaxElement::children 依源码顺序按需访问直接子元素。
前提　source 与 element 同属一个解析结果。
行为　节点使用上游 children_with_tokens，词元对应空遍历。把每个子元素包装成借用同一 source 的视图。
边界　按需交出节点和词元，保留空白与注释。迭代时使用现有树，避免物化子元素列表。
验证　从公开入口遍历含中文、BOM、CRLF 和残缺语法的节点与词元，逐字节重建原文。"
        )
    };
    pending_children()
}
