fn begin_inner(
    _version: FileVersion,
    _expected_bytes: Option<u32>,
    _byte_limit: u32,
) -> Result<FileInput, SourceInputError> {
    todo!(
        "目标　建立一份文件版本（file version）的接收对象。
前提　调用方提供身份、可选声明长度（declared length）和字节上限（byte limit）。
行为　已声明长度超过上限时返回 ByteLimitExceeded。否则保存三个输入，缓冲区（buffer）为 Some 空 Vec。
验证　用 begin 检查声明超限、声明为零及未知长度。成功时已接收字节数（received bytes）为零，无需预分配。"
    )
}

fn push_chunk_inner(
    _buffer: &mut Option<Vec<u8>>,
    _expected_bytes: Option<u32>,
    _byte_limit: u32,
    _offset: u32,
    _bytes: &[u8],
) -> Result<u32, SourceInputError> {
    todo!(
        "目标　在本接收对象上追加连续字节或确认相同的重放（replay）。
前提　buffer 为 Some 时存有长度 n 的连续前缀（prefix）。None 返回 Closed。
行为　偏移大于 n 或从前缀中跨过 n 时，返回 UnexpectedOffset。完全位于前缀内的块按字节比较，相同返回 n，不同返回第一处差异的 ReplayConflict。偏移为 n 时，空块返回 n。其余依次检查累加长度能否表示并满足字节上限（byte limit）、声明长度（declared length）以及 Vec::try_reserve。失败分别返回 ByteLimitExceeded、DeclaredLengthExceeded 或 AllocationFailed。预留成功后追加并返回新长度。
边界　写入前完成全部检查。任何失败保留已接收内容，块边界可截断 UTF-8 字符。
验证　从 push_chunk 核对跳过偏移、跨越前缀、相同重放、首处冲突、长度边界和错误后可继续完成。"
    )
}

fn finish_inner(
    _buffer: &mut Option<Vec<u8>>,
    _expected_bytes: Option<u32>,
) -> Result<Vec<u8>, SourceInputError> {
    todo!(
        "目标　从长度符合的接收对象移交完整缓冲区（buffer）。
行为　None 返回 Closed。声明长度（declared length）已知且尚未收齐时，报告 Incomplete 并保留 Some 及其内容。长度符合时从 Some 取出 Vec，置为 None。完成的壳侧随后交由 SourceText::from_bytes 检查编码。
验证　从 finish 核对过早结束可补块、成功结束返回完整源码以及无效 UTF-8（invalid UTF-8）后也已结束。"
    )
}

fn from_bytes_inner(
    _version: FileVersion,
    _bytes: Vec<u8>,
    _byte_limit: u32,
) -> Result<SourceText, SourceInputError> {
    todo!(
        "目标　将拥有的完整源码字节（source bytes）验证为源码文本（source text）。
行为　先比较实际字节数与字节上限（byte limit）。超限返回 ByteLimitExceeded。使用 String::from_utf8 消费 Vec 并复用其存储。失败时映射 Utf8Error 的合法前缀长度和可选的错误长度为 InvalidUtf8，释放失败的字节。成功时连同文件版本（file version）保存原文。
边界　保留中文、BOM、CRLF 及解释器声明（shebang）的全部字节。
验证　从 from_bytes 与 finish 比较相同输入，核对空文件、超限、首字节无效及文件尾（EOF）截断。"
    )
}

fn span_inner(_source: &SourceText, _start_byte: u32, _end_byte: u32) -> Option<SourceSpan> {
    todo!(
        "目标　验证字节范围（byte range）并创建源码位置（source span）。
行为　起点至终点按半开区间解释。范围须有序、界内且两端为 UTF-8 字符边界。合法时携带该文本的文件版本（file version）和原始端点。其它情况返回 None。
验证　从 span 核对中文字符边界、逆序、越界，以及文件尾的空范围。"
    )
}

fn slice_inner(_source: &SourceText, _span: SourceSpan) -> Option<&str> {
    todo!(
        "目标　借用源码位置（source span）所指的原始文本。
行为　先比较文件版本（file version）。身份相同时以安全的字符串范围访问检查半开区间（half-open range），返回借用（borrow）。身份不符或范围不合法时返回 None。
验证　从 slice 核对正确版本、同文件不同修订号（revision）、不同文件和零宽范围。"
    )
}

fn fmt_inner(_error: &SourceInputError, _formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    todo!(
        "目标　为每种源码输入错误（source input error）写出可读的错误说明。
行为　将原因和对应的字节上限、长度或偏移写入 formatter。无效 UTF-8（invalid UTF-8）区分已知错误长度与文件尾的不完整序列。传播格式化结果，保持错误变体（variant）及字段含义。
验证　从 Display 核对各变体有可区分的说明，附带的字节位置与结构化字段一致。"
    )
}
