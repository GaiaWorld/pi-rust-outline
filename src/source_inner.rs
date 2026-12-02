fn begin_inner(
    version: FileVersion,
    expected_bytes: Option<u32>,
    byte_limit: u32,
) -> Result<FileInput, SourceInputError> {
    if expected_bytes.is_some_and(|length| length > byte_limit) {
        return Err(SourceInputError::ByteLimitExceeded { limit: byte_limit });
    }

    // 声明长度（declared length）只作校验，缓冲区（buffer）随收到的字节增长。
    Ok(FileInput {
        version,
        expected_bytes,
        byte_limit,
        buffer: Some(Vec::new()),
    })
}

fn push_chunk_inner(
    buffer: &mut Option<Vec<u8>>,
    expected_bytes: Option<u32>,
    byte_limit: u32,
    offset: u32,
    bytes: &[u8],
) -> Result<u32, SourceInputError> {
    let buffer = buffer.as_mut().ok_or(SourceInputError::Closed)?;
    // 已接收字节数（received bytes）始终在 u32 字节上限（byte limit）内。
    let expected_offset = buffer.len() as u32;
    if offset != expected_offset {
        // 先检查完整范围。跨过已接收末尾的块按非预期偏移（unexpected offset）处理。
        let received = buffer
            .get(offset as usize..)
            .and_then(|remaining| remaining.get(..bytes.len()))
            .ok_or(SourceInputError::UnexpectedOffset {
                expected_offset,
                offset,
            })?;
        if let Some(index) = received.iter().zip(bytes).position(|(old, new)| old != new) {
            // 差异位于已验证的范围内，绝对偏移小于已接收字节数（received bytes）。
            return Err(SourceInputError::ReplayConflict {
                offset: offset + index as u32,
            });
        }
        return Ok(expected_offset);
    }

    // 长度无法用 u32 表示时也属于超过字节上限（byte limit exceeded）。
    // 先报告该错误，随后才检查声明长度（declared length）。
    let next_offset = u32::try_from(bytes.len())
        .ok()
        .and_then(|length| expected_offset.checked_add(length))
        .filter(|&length| length <= byte_limit)
        .ok_or(SourceInputError::ByteLimitExceeded { limit: byte_limit })?;
    if let Some(expected_bytes) = expected_bytes.filter(|&length| next_offset > length) {
        return Err(SourceInputError::DeclaredLengthExceeded { expected_bytes });
    }

    // 预留成功后追加已有容量中的字节。内存预留失败（allocation failed）保留前缀。
    buffer
        .try_reserve(bytes.len())
        .map_err(|_| SourceInputError::AllocationFailed)?;
    buffer.extend_from_slice(bytes);
    Ok(next_offset)
}

fn finish_inner(
    buffer: &mut Option<Vec<u8>>,
    expected_bytes: Option<u32>,
) -> Result<Vec<u8>, SourceInputError> {
    let received_bytes = buffer.as_ref().ok_or(SourceInputError::Closed)?.len() as u32;
    if let Some(expected_bytes) = expected_bytes.filter(|&length| received_bytes < length) {
        // 尚未收齐（incomplete）时原缓冲区（buffer）仍可用于续传。
        return Err(SourceInputError::Incomplete {
            expected_bytes,
            received_bytes,
        });
    }

    // 移交原缓冲区（buffer）的同时结束接收，后续由完整字节入口验证编码（encoding）。
    buffer.take().ok_or(SourceInputError::Closed)
}

fn from_bytes_inner(
    version: FileVersion,
    bytes: Vec<u8>,
    byte_limit: u32,
) -> Result<SourceText, SourceInputError> {
    if bytes.len() > byte_limit as usize {
        return Err(SourceInputError::ByteLimitExceeded { limit: byte_limit });
    }

    // 编码（encoding）检查接过存储的所有权（ownership），成功时保留全部原始字节。
    let text = String::from_utf8(bytes).map_err(|invalid| {
        let error = invalid.utf8_error();
        // 位置有输入长度限定，已知错误长度（error length）至多三个字节。
        // 无效 UTF-8（invalid UTF-8）转换为位置后，原缓冲区（buffer）随 invalid 释放。
        SourceInputError::InvalidUtf8 {
            valid_up_to: error.valid_up_to() as u32,
            error_len: error.error_len().map(|length| length as u8),
        }
    })?;
    Ok(SourceText { version, text })
}

fn span_inner(source: &SourceText, start_byte: u32, end_byte: u32) -> Option<SourceSpan> {
    // str::get 同时检查端点顺序、原文长度和两个 UTF-8 字符边界。
    source.text.get(start_byte as usize..end_byte as usize)?;
    Some(SourceSpan {
        version: source.version,
        start_byte,
        end_byte,
    })
}

fn slice_inner(source: &SourceText, span: SourceSpan) -> Option<&str> {
    // 相同数值的端点只有在同一文件版本（file version）内才指向同一位置。
    if source.version != span.version {
        return None;
    }
    // 在实际借用的原文上核对范围与 UTF-8 字符边界。
    source
        .text
        .get(span.start_byte as usize..span.end_byte as usize)
}

fn fmt_inner(error: &SourceInputError, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    match error {
        SourceInputError::ByteLimitExceeded { limit } => {
            write!(formatter, "超过 {limit} 字节的上限")
        }
        SourceInputError::DeclaredLengthExceeded { expected_bytes } => {
            write!(formatter, "超过声明长度 {expected_bytes} 字节")
        }
        SourceInputError::UnexpectedOffset {
            expected_offset,
            offset,
        } => write!(
            formatter,
            "非预期偏移 {offset}，下一块新增内容从字节 {expected_offset} 开始"
        ),
        SourceInputError::ReplayConflict { offset } => {
            write!(formatter, "重放冲突，首个不同的字节位于偏移 {offset}")
        }
        SourceInputError::Incomplete {
            expected_bytes,
            received_bytes,
        } => write!(
            formatter,
            "尚未收齐，声明长度为 {expected_bytes} 字节，已收到 {received_bytes} 字节"
        ),
        SourceInputError::InvalidUtf8 {
            valid_up_to,
            error_len: Some(length),
        } => write!(
            formatter,
            "无效 UTF-8，从字节偏移 {valid_up_to} 开始的 {length} 个字节有误"
        ),
        SourceInputError::InvalidUtf8 {
            valid_up_to,
            error_len: None,
        } => write!(
            formatter,
            "无效 UTF-8，文件尾从字节偏移 {valid_up_to} 开始的字符不完整"
        ),
        SourceInputError::AllocationFailed => formatter.write_str("内存预留失败"),
        SourceInputError::Closed => formatter.write_str("文件接收已结束"),
    }
}
