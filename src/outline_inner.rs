fn extract_inner(
    _source: &SourceText,
    _tree: &SourceFile,
) -> (Vec<OutlineRecord>, Vec<ByteRange>, usize) {
    todo!(
        "目标　从同次带类型的抽象语法树（AST）提取声明记录及显式属性。
前提　source 和 tree 对应同一份原始 UTF-8 字节及同次解析。
行为　先收集文件属性，然后按源码顺序发出上级及下级记录。为每条记录保存有效父级和排他子树终点。
范围　按语法角色保存整体、名称、可见性、属性、签名及主体。结构可识别而字段残缺时仍保留条目和已有证据。
边界　只保留原始范围和语法事实，不延长语法树持有。文件属性的排他终点标明共享属性表的文件前缀。
验证　对含同名声明、嵌套块、组导入、残缺模块、宏参数和元组结构体 where 的输入核对两种构造入口。"
    )
}

fn direct_children_inner<'a>(
    _outline: &'a FileOutline,
    _indices: Range<usize>,
) -> impl Iterator<Item = OutlineNode<'a>> + 'a {
    let pending: fn() -> std::iter::Once<OutlineNode<'a>> = || {
        todo!(
            "目标　按源码顺序交出指定区间内的直接下级。
行为　先访问区间首条记录，再以其排他子树终点定位下一条。到区间终点停止。
验证　用 roots 和 children 对照有嵌套下级的相邻条目，空区间及末级条目返回空遍历。"
        )
    };
    pending()
}

fn nodes_inner<'a>(
    _outline: &'a FileOutline,
    _indices: Range<usize>,
) -> impl Iterator<Item = OutlineNode<'a>> + 'a {
    let pending: fn() -> std::iter::Once<OutlineNode<'a>> = || {
        todo!(
            "目标　按指定连续记录区间遍历所有条目。
行为　逐个交出借用 outline 的条目，保留先上级后下级的顺序和空区间语义。
验证　对照 nodes 的全部顺序及 descendants 的完整子树区间，后者从首个下级开始。"
        )
    };
    pending()
}

fn attributes_inner<'a>(
    _source: &'a SourceText,
    _attributes: &'a [ByteRange],
) -> impl Iterator<Item = SourceSpan> + 'a {
    let pending: fn() -> std::iter::Once<SourceSpan> = || {
        todo!(
            "目标　从选定文件或条目的属性区间读取有效源码位置。
行为　借用当前 source 和属性范围，按顺序交出通过 SourceText::span 校验的位置。
验证　核对文件内层属性、声明外层属性、原文字节及无属性条目的空遍历。"
        )
    };
    pending()
}

fn span_inner(_source: &SourceText, _range: Option<&ByteRange>) -> Option<SourceSpan> {
    todo!(
        "目标　读取归属本文件的可选源码位置。
行为　缺少内部范围时返回 None。存在时将端点交给同一份 SourceText 校验。
验证　用各公开位置入口读取中文和残缺条目，通过 SourceText::slice 对照原文。"
    )
}

fn parent_inner(_outline: &FileOutline, _index: Option<usize>) -> Option<OutlineNode<'_>> {
    todo!(
        "目标　将当前大纲内的可选父级位置转为只读条目。
行为　已存父级索引引用同一大纲中的上级。没有父级索引时表示直接隶属文件，返回 None。
验证　从顶层和块作用域内分别查询 parent，并对照相应上级的 children。"
    )
}

fn kind_inner<'a>(
    _source: &'a SourceText,
    _syntax_kind: SyntaxKind,
    OutlineKindFields {
        module_form: _module_form,
        use_tree_form: _use_tree_form,
        trait_alias: _trait_alias,
        path: _path,
        alias: _alias,
        for_span: _for_span,
        trait_span: _trait_span,
        self_type_span: _self_type_span,
    }: &OutlineKindFields,
) -> OutlineNodeKind<'a> {
    todo!(
        "目标　将已保存的语法种类和适用字段映射为 OutlineNodeKind。
行为　保留模块及导入形式，在 Impl 等带范围的变体中用同一份 source 校验位置和借用别名。
边界　可选字段缺失时继续提供已知变体和其余有效字段。
验证　从 kind 核对内联、外置和残缺模块，带残缺目标的 impl，组导入、通配及下划线别名。"
    )
}

fn name_inner<'a>(
    _source: &'a SourceText,
    OutlineNameRange {
        span: _span,
        missing: _missing,
    }: &OutlineNameRange,
) -> OutlineName<'a> {
    todo!(
        "目标　从当前原文及名称记录提供能确定的名称状态。
行为　范围有效时返回原始拼写和位置。没有范围时按已保存的缺失标记报告无名称或缺名。
验证　保留 r# 标识符原字节，分别核对没有名称的 const _ 和缺名模块。"
    )
}

fn link_span_inner(
    _outline: (ParseKey, &SourceText),
    _target: (ParseKey, &SourceText),
    _span: Option<&ByteRange>,
) -> Result<SourceSpan, OutlineLinkError> {
    todo!(
        "目标　为 OutlineNode::syntax 交出可用于定位的同版非空位置。
行为　解析键（parse key）不同时先返回 ParseKeyMismatch。键相同时比较源码文本（source text）的对象身份，身份不同时返回 SourceMismatch。范围缺失、无效或为空时返回 NodeUnavailable。
边界　同源且范围有效时返回位置，精确节点由 ParsedFile::node_at 复核。
验证　核对旧版、不同 Rust 版本（edition）、同键不同源码对象及确切位置缺失的优先顺序。"
    )
}

fn format_link_error_inner(
    _error: &OutlineLinkError,
    _formatter: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    todo!(
        "目标　使 OutlineLinkError 对调用方提供可读原因。
行为　按变体区分键不同、原文对象不同及节点不可定位。键不同时报告期望键和实际键。
验证　为每个变体生成显示文本，核对具体原因和键值。"
    )
}
