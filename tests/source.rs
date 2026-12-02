//! 通过公开接口（API）核对源码输入在各目标上的可观察结果。
//!
//! Linux 和 Windows 的原生测试（native tests）由 Cargo 运行。浏览器的专用工作线程
//! （Dedicated Web Worker）通过 WebAssembly（Wasm）测试入口调用同一组断言。
//! 所有输入都在内存中构造，各测试用例独立推进自己的文件接收（file input）。

use pi_rust_outline::source::{FileInput, FileVersion, SourceInputError, SourceText};

// @trace 1
/// 对照 `SourceText::from_bytes` 和 `FileInput` 的整文件、分块入口。
/// 有无声明长度（declared length）时都遍历每个字节切分点，含空块、中文、BOM 和 CRLF。
/// `text`、`span`、`slice` 分别核对原字节、位置相等和范围读回。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_complete_and_chunked_inputs_preserve_original_bytes() {
    let version = FileVersion {
        file_id: 0,
        revision: 0,
    };
    let raw = "\u{feff}#!/usr/bin/env rust\r\n// 中\r\n";
    let bytes = raw.as_bytes();
    let length = bytes.len() as u32;
    let start = raw.find('中').unwrap() as u32;
    let end = start + '中'.len_utf8() as u32;
    let complete = SourceText::from_bytes(version, bytes.to_vec(), length).unwrap();
    let span = complete.span(start, end).unwrap();
    assert_eq!(complete.version(), version);
    assert_eq!(complete.text().as_bytes(), bytes);
    assert_eq!(complete.slice(span), Some("中"));

    for declared_length in [Some(length), None] {
        for split in 0..=bytes.len() {
            let mut input = FileInput::begin(version, declared_length, length).unwrap();
            assert_eq!(input.version(), version);
            assert_eq!(input.received_bytes(), Some(0));
            assert_eq!(input.push_chunk(0, &bytes[..split]), Ok(split as u32));
            assert_eq!(input.push_chunk(split as u32, &bytes[split..]), Ok(length));
            let finished = input.finish().unwrap();
            assert_eq!(finished.version(), version);
            assert_eq!(finished.text().as_bytes(), bytes);
            assert_eq!(finished.span(start, end), Some(span));
            assert_eq!(finished.slice(span), Some("中"));
        }
    }
}

// @trace 2
/// 通过 `FileInput::push_chunk`、`finish` 和释放（drop）交错推进不同文件版本（file version）。
/// 用 `SourceText::slice` 在接收中及结束后确认旧源码可读。
/// 一份接收提前完成、编码失败、释放或成功结束后，另一份接收均能继续。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_file_versions_can_finish_independently() {
    let previous = FileVersion {
        file_id: 1,
        revision: 0,
    };
    let next = FileVersion {
        file_id: 1,
        revision: 1,
    };
    let other = FileVersion {
        file_id: 2,
        revision: 0,
    };
    let old = SourceText::from_bytes(previous, b"old".to_vec(), 3).unwrap();
    let old_span = old.span(0, 3).unwrap();
    let mut update = FileInput::begin(next, Some(3), 3).unwrap();
    let mut separate = FileInput::begin(other, None, 3).unwrap();

    assert_eq!(update.push_chunk(0, b"ne"), Ok(2));
    assert_eq!(separate.push_chunk(0, b"a"), Ok(1));
    assert_eq!(old.slice(old_span), Some("old"));
    assert_eq!(
        update.finish().err(),
        Some(SourceInputError::Incomplete {
            expected_bytes: 3,
            received_bytes: 2,
        })
    );
    drop(update);
    assert_eq!(separate.received_bytes(), Some(1));

    let mut rejected = FileInput::begin(next, Some(1), 1).unwrap();
    assert_eq!(rejected.push_chunk(0, &[0x80]), Ok(1));
    assert_eq!(
        rejected.finish().err(),
        Some(SourceInputError::InvalidUtf8 {
            valid_up_to: 0,
            error_len: Some(1),
        })
    );
    assert_eq!(separate.received_bytes(), Some(1));
    assert_eq!(separate.push_chunk(1, b"b"), Ok(2));
    assert_eq!(old.slice(old_span), Some("old"));

    let mut retry = FileInput::begin(next, Some(3), 3).unwrap();
    assert_eq!(retry.push_chunk(0, b"new"), Ok(3));
    let updated = retry.finish().unwrap();
    assert_eq!(updated.version(), next);
    assert_eq!(updated.text(), "new");
    assert_eq!(separate.received_bytes(), Some(2));
    assert_eq!(separate.push_chunk(2, b"c"), Ok(3));
    let completed = separate.finish().unwrap();
    assert_eq!(completed.version(), other);
    assert_eq!(completed.text(), "abc");
    assert_eq!(old.version(), previous);
    assert_eq!(old.slice(old_span), Some("old"));
}

// @trace 3
/// 通过 `FileInput::push_chunk` 核对前缀内部重放（replay）、空块、跨越末尾和偏移空洞。
/// 用 `received_bytes` 和 `finish` 验证拒绝后长度、原字节及续传结果。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_replay_checks_the_prefix_without_changing_it() {
    let version = FileVersion {
        file_id: 3,
        revision: 1,
    };
    let mut input = FileInput::begin(version, None, 6).unwrap();
    assert_eq!(input.push_chunk(0, b"abcd"), Ok(4));
    assert_eq!(input.push_chunk(1, b"bc"), Ok(4));
    assert_eq!(input.push_chunk(2, b"cd"), Ok(4));
    for offset in 0..=4 {
        assert_eq!(input.push_chunk(offset, b""), Ok(4));
    }
    assert_eq!(
        input.push_chunk(1, b"bXX"),
        Err(SourceInputError::ReplayConflict { offset: 2 })
    );
    assert_eq!(input.received_bytes(), Some(4));
    assert_eq!(
        input.push_chunk(1, b"XX"),
        Err(SourceInputError::ReplayConflict { offset: 1 })
    );
    assert_eq!(input.received_bytes(), Some(4));
    for (offset, bytes) in [(3, &b"Xe"[..]), (5, &b"e"[..]), (u32::MAX, &b""[..])] {
        assert_eq!(
            input.push_chunk(offset, bytes),
            Err(SourceInputError::UnexpectedOffset {
                expected_offset: 4,
                offset,
            })
        );
        assert_eq!(input.received_bytes(), Some(4));
    }
    assert_eq!(input.push_chunk(4, b"ef"), Ok(6));
    assert_eq!(input.finish().unwrap().text(), "abcdef");
}

// @trace 4
/// 用 `FileInput::begin` 和 `SourceText::from_bytes` 核对零上限及超限拒绝。
/// 用 `push_chunk` 同时违反偏移、字节上限（byte limit）和声明长度（declared length），
/// 一次排除一个条件，确认错误顺序以及 `finish` 得到未受影响的字节。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_byte_and_declared_length_limits_preserve_received_bytes() {
    let version = FileVersion {
        file_id: 4,
        revision: 1,
    };
    assert_eq!(
        FileInput::begin(version, Some(5), 4).err(),
        Some(SourceInputError::ByteLimitExceeded { limit: 4 })
    );
    assert_eq!(
        SourceText::from_bytes(version, vec![0x80], 0).err(),
        Some(SourceInputError::ByteLimitExceeded { limit: 0 })
    );

    let mut empty = FileInput::begin(version, Some(0), 0).unwrap();
    assert_eq!(empty.received_bytes(), Some(0));
    assert_eq!(
        empty.push_chunk(0, b"x"),
        Err(SourceInputError::ByteLimitExceeded { limit: 0 })
    );
    assert_eq!(empty.push_chunk(0, b""), Ok(0));
    assert_eq!(empty.finish().unwrap().text(), "");
    assert_eq!(
        SourceText::from_bytes(version, Vec::new(), 0)
            .unwrap()
            .text(),
        ""
    );

    let mut input = FileInput::begin(version, Some(3), 4).unwrap();
    assert_eq!(input.push_chunk(0, b"a"), Ok(1));
    assert_eq!(
        input.push_chunk(2, b"bcde"),
        Err(SourceInputError::UnexpectedOffset {
            expected_offset: 1,
            offset: 2,
        })
    );
    assert_eq!(input.received_bytes(), Some(1));
    assert_eq!(
        input.push_chunk(1, b"bcde"),
        Err(SourceInputError::ByteLimitExceeded { limit: 4 })
    );
    assert_eq!(input.received_bytes(), Some(1));
    assert_eq!(
        input.push_chunk(1, b"bcd"),
        Err(SourceInputError::DeclaredLengthExceeded { expected_bytes: 3 })
    );
    assert_eq!(input.received_bytes(), Some(1));
    assert_eq!(input.push_chunk(1, b"bc"), Ok(3));
    assert_eq!(input.finish().unwrap().text(), "abc");
}

// @trace 5
/// 在 UTF-8 字符中间调用 `FileInput::finish`，确认尚未收齐（incomplete）优先于编码检查。
/// 通过 `push_chunk` 补块后应得到完整文本，随后两条入口均返回已结束（closed）。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_incomplete_input_can_be_finished_after_appending() {
    let version = FileVersion {
        file_id: 5,
        revision: 1,
    };
    let bytes = "中".as_bytes();
    let mut input = FileInput::begin(version, Some(3), 3).unwrap();
    assert_eq!(input.push_chunk(0, &bytes[..1]), Ok(1));
    assert_eq!(
        input.finish().err(),
        Some(SourceInputError::Incomplete {
            expected_bytes: 3,
            received_bytes: 1,
        })
    );
    assert_eq!(input.received_bytes(), Some(1));
    assert_eq!(input.push_chunk(1, &bytes[1..]), Ok(3));
    let finished = input.finish().unwrap();
    assert_eq!(finished.version(), version);
    assert_eq!(finished.text().as_bytes(), bytes);
    assert_eq!(input.version(), version);
    assert_eq!(input.received_bytes(), None);
    assert_eq!(input.push_chunk(3, b""), Err(SourceInputError::Closed));
    assert_eq!(input.finish().err(), Some(SourceInputError::Closed));
}

// @trace 6
/// 用 `SourceText::from_bytes` 与 `FileInput::finish` 比较无效 UTF-8（invalid UTF-8）
/// 的偏移和长度，包含首字节错误、中途错误和文件尾截断。完整失败后核对接收已结束（closed）。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_invalid_utf8_reports_offset_and_closes_complete_input() {
    let version = FileVersion {
        file_id: 6,
        revision: 1,
    };
    let cases: [(&[u8], u32, Option<u8>); 3] = [
        (&[b'A', 0xe4, 0xb8, b'B'], 1, Some(2)),
        (&[b'A', 0xe4, 0xb8], 1, None),
        (&[0x80], 0, Some(1)),
    ];
    for (bytes, valid_up_to, error_len) in cases {
        let length = bytes.len() as u32;
        let expected = SourceInputError::InvalidUtf8 {
            valid_up_to,
            error_len,
        };
        let direct_error = SourceText::from_bytes(version, bytes.to_vec(), length)
            .err()
            .unwrap();
        assert_eq!(direct_error, expected);

        let mut input = FileInput::begin(version, Some(length), length).unwrap();
        assert_eq!(input.push_chunk(0, &bytes[..1]), Ok(1));
        assert_eq!(input.push_chunk(1, &bytes[1..]), Ok(length));
        assert_eq!(input.finish().err(), Some(expected));
        assert_eq!(input.version(), version);
        assert_eq!(input.received_bytes(), None);
        assert_eq!(input.push_chunk(0, b""), Err(SourceInputError::Closed));
        assert_eq!(input.finish().err(), Some(SourceInputError::Closed));
    }
}

// @trace 7
/// 用 `SourceText::span` 核对 UTF-8 字符内部、逆序、越界以及合法空范围。
/// 用位置的三个只读出口及 `SourceText::slice` 验证文件版本（file version）和端点。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_spans_require_utf8_character_boundaries_and_the_same_version() {
    let version = FileVersion {
        file_id: 7,
        revision: 1,
    };
    let raw = "\u{feff}// 中\r\n";
    let source = SourceText::from_bytes(version, raw.as_bytes().to_vec(), 11).unwrap();
    let span = source.span(6, 9).unwrap();
    assert_eq!(span.version(), version);
    assert_eq!(span.start_byte(), 6);
    assert_eq!(span.end_byte(), 9);
    assert_eq!(source.slice(span), Some("中"));
    assert_eq!(source.slice(source.span(0, 11).unwrap()), Some(raw));
    assert_eq!(source.slice(source.span(0, 0).unwrap()), Some(""));
    assert_eq!(source.slice(source.span(6, 6).unwrap()), Some(""));
    assert_eq!(source.slice(source.span(11, 11).unwrap()), Some(""));
    for (start, end) in [(1, 3), (7, 9), (6, 7), (7, 7), (9, 6), (0, 12), (12, 12)] {
        assert_eq!(source.span(start, end), None);
    }
    for different in [
        FileVersion {
            file_id: 8,
            ..version
        },
        FileVersion {
            revision: 2,
            ..version
        },
    ] {
        let other = SourceText::from_bytes(different, raw.as_bytes().to_vec(), 11).unwrap();
        assert_eq!(other.slice(span), None);
    }
}

// @trace 8
/// 通过标准库错误特征（Error trait）读取 `SourceInputError` 的显示（Display）文本。
/// 每个变体（variant）核对原因和数值的对应，另核对无效 UTF-8（invalid UTF-8）的文件尾截断。
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn test_error_messages_include_the_structured_byte_values() {
    let cases = [
        (
            SourceInputError::ByteLimitExceeded { limit: 11 },
            "超过",
            " 11 字节的上限",
        ),
        (
            SourceInputError::DeclaredLengthExceeded { expected_bytes: 13 },
            "超过声明长度",
            " 13 字节",
        ),
        (
            SourceInputError::UnexpectedOffset {
                expected_offset: 17,
                offset: 19,
            },
            "非预期偏移 19，",
            "从字节 17 开始",
        ),
        (
            SourceInputError::ReplayConflict { offset: 23 },
            "重放冲突，首个不同的字节",
            "偏移 23",
        ),
        (
            SourceInputError::Incomplete {
                expected_bytes: 31,
                received_bytes: 29,
            },
            "尚未收齐，声明长度为 31 字节",
            "已收到 29 字节",
        ),
        (
            SourceInputError::InvalidUtf8 {
                valid_up_to: 37,
                error_len: Some(2),
            },
            "无效 UTF-8",
            "偏移 37 开始的 2 个字节有误",
        ),
        (
            SourceInputError::InvalidUtf8 {
                valid_up_to: 37,
                error_len: None,
            },
            "无效 UTF-8，文件尾从字节偏移 37 开始",
            "字符不完整",
        ),
        (
            SourceInputError::AllocationFailed,
            "内存预留失败",
            "预留失败",
        ),
        (SourceInputError::Closed, "文件接收", "已结束"),
    ];
    for (error, cause, details) in cases {
        let error: &dyn std::error::Error = &error;
        let message = error.to_string();
        assert!(
            message.starts_with(cause),
            "{error:?} 的说明应以 {cause:?} 开始"
        );
        assert!(
            message.ends_with(details),
            "{error:?} 的说明应以 {details:?} 结束"
        );
    }
}

/// 在专用工作线程（Dedicated Web Worker）中执行与原生相同的八组断言。
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn run_source_tests() -> u32 {
    let cases = [
        test_complete_and_chunked_inputs_preserve_original_bytes as fn(),
        test_file_versions_can_finish_independently,
        test_replay_checks_the_prefix_without_changing_it,
        test_byte_and_declared_length_limits_preserve_received_bytes,
        test_incomplete_input_can_be_finished_after_appending,
        test_invalid_utf8_reports_offset_and_closes_complete_input,
        test_spans_require_utf8_character_boundaries_and_the_same_version,
        test_error_messages_include_the_structured_byte_values,
    ];
    for case in &cases {
        case();
    }
    cases.len() as u32
}
