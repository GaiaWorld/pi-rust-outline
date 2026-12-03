//! 使用公开的文件清单（inventory）与输入会话（input session）核对逐文件接收和发布。

use std::error::Error;
use std::sync::Arc;

use pi_rust_outline::inventory::{FileInventory, InventoryEntry, VirtualPath};
use pi_rust_outline::source::{FileVersion, SourceInputError, SourceText};
use pi_rust_outline::submission::{
    FileContent, FileContentStatus, SourceSession, SourceSessionError,
};

const FIRST_FILE: u64 = 0;
const SECOND_FILE: u64 = 1;
const NON_RUST_FILE: u64 = 2;
const MARKED_RUST_FILE: u64 = 3;

/// 在两个虚拟根（virtual root）登记同名路径，另建显式覆盖后缀判定的文件条目。
fn inventory() -> Arc<FileInventory> {
    let entries = [
        (0, "src/lib.rs", FIRST_FILE, None),
        (1, "src/lib.rs", SECOND_FILE, None),
        (1, "src/excluded.rs", NON_RUST_FILE, Some(false)),
        (1, "src/template", MARKED_RUST_FILE, Some(true)),
    ];
    Arc::new(
        FileInventory::new(
            entries.map(|(root, relative, file_id, rust)| InventoryEntry::File {
                path: VirtualPath::new(root, relative).unwrap(),
                file_id,
                rust,
            }),
            [],
        )
        .unwrap(),
    )
}

/// 调用方分别提供文件标识（file ID）和修订号（revision）。
fn version(file_id: u64, revision: u64) -> FileVersion {
    FileVersion { file_id, revision }
}

/// 通过 `content` 核对当前文件版本（file version）以及共享的是发布时的同一份文本。
fn assert_published(session: &SourceSession, version: FileVersion, source: &Arc<SourceText>) {
    let content = session.content(version.file_id).unwrap();
    assert_eq!(content.latest, FileContentStatus::Published { version });
    assert_eq!(source.version(), version);
    assert!(Arc::ptr_eq(content.published.unwrap(), source));
}

/// 无效 UTF-8（invalid UTF-8）或不可用的终态都拒绝同版内容操作。
fn assert_terminal_rejects_content(session: &mut SourceSession, version: FileVersion) {
    let conflict = SourceSessionError::VersionConflict { version };
    let not_receiving = SourceSessionError::NotReceiving { version };
    assert_eq!(session.begin(version, None).err().as_ref(), Some(&conflict));
    assert_eq!(
        session.submit(version, b"a".to_vec()).err().as_ref(),
        Some(&conflict)
    );
    assert_eq!(
        session.push_chunk(version, 0, b"a").err().as_ref(),
        Some(&not_receiving)
    );
    assert_eq!(session.finish(version).err().as_ref(), Some(&not_receiving));
}

// @trace 1
/// 用五个写入入口核对文件标识（file ID）和 Rust 文件类别先于内容或接收状态。
#[test]
fn test_content_and_write_operations_check_inventory() {
    let mut session = SourceSession::new(inventory(), 1);
    for (file_id, expected) in [
        (
            NON_RUST_FILE,
            SourceSessionError::NonRustFile {
                file_id: NON_RUST_FILE,
            },
        ),
        (
            u64::MAX,
            SourceSessionError::UnknownFile { file_id: u64::MAX },
        ),
    ] {
        let file_version = version(file_id, 0);
        assert!(session.content(file_id).is_none());
        let errors = [
            session.begin(file_version, Some(2)).err(),
            session.push_chunk(file_version, 9, b"a").err(),
            session.finish(file_version).err(),
            session.submit(file_version, vec![0xff, 0xff]).err(),
            session.mark_unavailable(file_version, String::new()).err(),
        ];
        for error in errors {
            assert_eq!(error.as_ref(), Some(&expected));
        }
    }
    for file_id in [FIRST_FILE, SECOND_FILE, MARKED_RUST_FILE] {
        let content = session.content(file_id).unwrap();
        assert_eq!(content.latest, FileContentStatus::Declared);
        assert!(content.published.is_none());
    }

    let first_marked = version(MARKED_RUST_FILE, 0);
    let next_marked = version(MARKED_RUST_FILE, 1);
    let unavailable_marked = version(MARKED_RUST_FILE, 2);
    assert_eq!(session.begin(first_marked, Some(1)), Ok(()));
    assert_eq!(session.push_chunk(first_marked, 0, b"a"), Ok(1));
    assert_eq!(session.finish(first_marked).unwrap().text(), "a");
    assert_eq!(
        session.submit(next_marked, b"b".to_vec()).unwrap().text(),
        "b"
    );
    assert_eq!(
        session.mark_unavailable(unavailable_marked, "读取失败".to_owned()),
        Ok(()),
    );
    let content = session.content(MARKED_RUST_FILE).unwrap();
    assert_eq!(
        content.latest,
        FileContentStatus::Unavailable {
            version: unavailable_marked,
            reason: "读取失败"
        },
    );
    assert_eq!(content.published.unwrap().version(), next_marked);
}

// @trace 2
/// 对两个根交错提交，先发布第二个文件，并比较整文件和分块入口的原始字节及位置。
#[test]
fn test_interleaved_inputs_publish_when_each_file_is_complete() {
    let inventory = inventory();
    let mut chunked = SourceSession::new(Arc::clone(&inventory), 100);
    let mut complete = SourceSession::new(inventory, 100);
    let first = version(FIRST_FILE, 0);
    let second = version(SECOND_FILE, 4);
    let text = "\u{feff}// 中\r\nfn broken(\r\n";
    let bytes = text.as_bytes();
    let start = text.find('中').unwrap();
    let split = start + 1;

    assert_eq!(chunked.begin(first, Some(bytes.len() as u32)), Ok(()));
    assert_eq!(
        chunked.push_chunk(first, 0, &bytes[..split]),
        Ok(split as u32)
    );
    assert_eq!(chunked.begin(second, None), Ok(()));
    assert_eq!(chunked.push_chunk(second, 0, b"mod second;"), Ok(11));
    let second_source = chunked.finish(second).unwrap();
    assert_eq!(second_source.version(), second);
    assert_eq!(second_source.text(), "mod second;");
    assert!(chunked.content(FIRST_FILE).unwrap().published.is_none());

    assert_eq!(
        chunked.push_chunk(first, split as u32, &bytes[split..]),
        Ok(bytes.len() as u32),
    );
    let actual = chunked.finish(first).unwrap();
    let expected = complete.submit(first, bytes.to_vec()).unwrap();
    assert_eq!(actual.version(), expected.version());
    assert_eq!(actual.text().as_bytes(), bytes);
    assert_eq!(expected.text().as_bytes(), bytes);
    let span = actual
        .span(start as u32, (start + '中'.len_utf8()) as u32)
        .unwrap();
    assert_eq!(expected.slice(span), Some("中"));
    assert_eq!(actual.slice(span), expected.slice(span));
    assert_published(&chunked, first, &actual);
    assert_published(&complete, first, &expected);
}

// @trace 3
/// 相同文件版本（file version）的同声明开始及相同前缀可重放，失败后可以补齐。
#[test]
fn test_replay_and_input_errors_preserve_the_received_prefix() {
    let mut session = SourceSession::new(inventory(), 5);
    let file_version = version(FIRST_FILE, 0);

    assert_eq!(session.begin(file_version, Some(4)), Ok(()));
    assert_eq!(session.push_chunk(file_version, 0, b"ab"), Ok(2));
    assert_eq!(session.begin(file_version, Some(4)), Ok(()));
    assert_eq!(
        session.begin(file_version, None),
        Err(SourceSessionError::VersionConflict {
            version: file_version
        }),
    );
    assert_eq!(session.push_chunk(file_version, 1, b"b"), Ok(2));
    assert_eq!(
        session.push_chunk(file_version, 0, b"ax"),
        Err(SourceSessionError::Input(
            SourceInputError::ReplayConflict { offset: 1 }
        )),
    );
    for (offset, bytes) in [(3, &b"c"[..]), (1, &b"bc"[..])] {
        assert_eq!(
            session.push_chunk(file_version, offset, bytes),
            Err(SourceSessionError::Input(
                SourceInputError::UnexpectedOffset {
                    expected_offset: 2,
                    offset,
                }
            )),
        );
    }
    assert_eq!(
        session.push_chunk(file_version, 2, b"cde"),
        Err(SourceSessionError::Input(
            SourceInputError::DeclaredLengthExceeded { expected_bytes: 4 }
        )),
    );
    assert_eq!(
        session.finish(file_version).err(),
        Some(SourceSessionError::Input(SourceInputError::Incomplete {
            expected_bytes: 4,
            received_bytes: 2,
        })),
    );
    assert_eq!(
        session.content(FIRST_FILE).unwrap().latest,
        FileContentStatus::Receiving {
            version: file_version,
            expected_bytes: Some(4),
            received_bytes: 2,
        },
    );
    assert_eq!(session.push_chunk(file_version, 2, b"cd"), Ok(4));
    assert_eq!(session.finish(file_version).unwrap().text(), "abcd");
}

// @trace 4
/// 未接纳的超限请求保留活动版本，零字节上限（byte limit）允许两种空文件提交。
#[test]
fn test_byte_limit_rejection_does_not_advance_revision() {
    let inventory = inventory();
    let mut session = SourceSession::new(Arc::clone(&inventory), 2);
    let current = version(FIRST_FILE, 1);
    let next = version(FIRST_FILE, 9);
    let limit_error = SourceSessionError::Input(SourceInputError::ByteLimitExceeded { limit: 2 });
    let previous = session
        .submit(version(FIRST_FILE, 0), b"x".to_vec())
        .unwrap();

    assert_eq!(session.begin(current, None), Ok(()));
    assert_eq!(session.push_chunk(current, 0, b"a"), Ok(1));
    assert_eq!(
        session.begin(next, Some(3)).err().as_ref(),
        Some(&limit_error)
    );
    assert_eq!(
        session.submit(next, vec![0xff; 3]).err().as_ref(),
        Some(&limit_error)
    );
    assert_eq!(
        session.push_chunk(current, 1, b"bc").err().as_ref(),
        Some(&limit_error),
    );
    assert_eq!(
        session.push_chunk(next, 0, b"b"),
        Err(SourceSessionError::NotReceiving { version: next }),
    );
    assert_eq!(
        session.finish(next).err(),
        Some(SourceSessionError::NotReceiving { version: next })
    );
    let content = session.content(FIRST_FILE).unwrap();
    assert_eq!(
        content.latest,
        FileContentStatus::Receiving {
            version: current,
            expected_bytes: None,
            received_bytes: 1
        },
    );
    assert!(Arc::ptr_eq(content.published.unwrap(), &previous));
    assert_eq!(session.push_chunk(current, 0, b"a"), Ok(1));
    assert_eq!(session.finish(current).unwrap().text(), "a");

    let mut empty = SourceSession::new(inventory, 0);
    let zero_limit = SourceSessionError::Input(SourceInputError::ByteLimitExceeded { limit: 0 });
    assert_eq!(
        empty.begin(current, Some(1)).err().as_ref(),
        Some(&zero_limit)
    );
    assert_eq!(
        empty.submit(current, b"a".to_vec()).err().as_ref(),
        Some(&zero_limit)
    );
    let content = empty.content(FIRST_FILE).unwrap();
    assert_eq!(content.latest, FileContentStatus::Declared);
    assert!(content.published.is_none());
    assert!(empty.submit(current, Vec::new()).unwrap().text().is_empty());
    assert_eq!(empty.begin(next, Some(0)), Ok(()));
    assert!(empty.finish(next).unwrap().text().is_empty());
}

// @trace 5
/// 迟到的旧版在所有写入入口一致报告过期，即使它曾发布或仍有调用方持有。
#[test]
fn test_newer_revision_supersedes_reception_and_rejects_late_requests() {
    let mut session = SourceSession::new(inventory(), 16);
    let earliest = version(FIRST_FILE, 0);
    let receiving = version(FIRST_FILE, 3);
    let latest = version(FIRST_FILE, u64::MAX);
    let original = session.submit(earliest, b"original".to_vec()).unwrap();
    assert_eq!(session.begin(receiving, None), Ok(()));
    assert_eq!(session.push_chunk(receiving, 0, b"old"), Ok(3));
    assert_eq!(session.begin(latest, Some(3)), Ok(()));

    for requested in [earliest, receiving] {
        let expected = SourceSessionError::StaleVersion { requested, latest };
        for error in [
            session.begin(requested, None).err(),
            session.push_chunk(requested, 0, b"old").err(),
            session.finish(requested).err(),
            session.submit(requested, b"original".to_vec()).err(),
            session.mark_unavailable(requested, String::new()).err(),
        ] {
            assert_eq!(error.as_ref(), Some(&expected));
        }
    }
    let content = session.content(FIRST_FILE).unwrap();
    assert_eq!(
        content.latest,
        FileContentStatus::Receiving {
            version: latest,
            expected_bytes: Some(3),
            received_bytes: 0
        },
    );
    assert!(Arc::ptr_eq(content.published.unwrap(), &original));
    assert_eq!(session.push_chunk(latest, 0, b"new"), Ok(3));
    let new_source = session.finish(latest).unwrap();
    assert_eq!(new_source.text(), "new");
    assert_published(&session, latest, &new_source);
    drop(session);
    assert_eq!(original.text(), "original");
}

// @trace 6
/// 同版的完整字节和完成请求共享已经发布的源码，冲突及缺少接收的请求保持状态。
#[test]
fn test_published_text_is_shared_only_for_valid_replays() {
    let inventory = inventory();
    let mut session = SourceSession::new(Arc::clone(&inventory), 10);
    assert!(std::ptr::eq(session.inventory(), inventory.as_ref()));
    let file_version = version(FIRST_FILE, 2);
    let newer = version(FIRST_FILE, 3);
    assert_eq!(
        session.push_chunk(file_version, 0, b"abc"),
        Err(SourceSessionError::NotReceiving {
            version: file_version
        }),
    );
    assert_eq!(
        session.finish(newer).err(),
        Some(SourceSessionError::NotReceiving { version: newer }),
    );
    assert_eq!(session.begin(file_version, None), Ok(()));
    assert_eq!(
        session.submit(file_version, b"abc".to_vec()).err(),
        Some(SourceSessionError::VersionConflict {
            version: file_version
        }),
    );
    assert_eq!(session.push_chunk(file_version, 0, b"abc"), Ok(3));
    let published = session.finish(file_version).unwrap();
    assert!(Arc::ptr_eq(
        &published,
        &session.finish(file_version).unwrap()
    ));
    assert!(Arc::ptr_eq(
        &published,
        &session.submit(file_version, b"abc".to_vec()).unwrap()
    ));
    assert_eq!(
        session.submit(file_version, b"abd".to_vec()).err(),
        Some(SourceSessionError::VersionConflict {
            version: file_version
        }),
    );
    assert_eq!(
        session.begin(file_version, None),
        Err(SourceSessionError::VersionConflict {
            version: file_version
        }),
    );
    assert_eq!(
        session.push_chunk(file_version, 0, b"abc"),
        Err(SourceSessionError::NotReceiving {
            version: file_version
        }),
    );
    assert_published(&session, file_version, &published);
}

// @trace 7
/// 校验两种提交方式的 UTF-8 失败信息、失败后的最新状态及已有文本的可读性。
#[test]
fn test_invalid_utf8_ends_the_attempt_and_preserves_last_publication() {
    for (bytes, error_len) in [([b'a', 0xff], Some(1)), ([b'a', 0xe4], None)] {
        for use_chunks in [false, true] {
            let mut session = SourceSession::new(inventory(), 8);
            let old = session
                .submit(version(FIRST_FILE, 0), b"valid".to_vec())
                .unwrap();
            let invalid = version(FIRST_FILE, 1);
            let failure = if use_chunks {
                assert_eq!(session.begin(invalid, Some(2)), Ok(()));
                assert_eq!(session.push_chunk(invalid, 0, &bytes[..1]), Ok(1));
                assert_eq!(session.push_chunk(invalid, 1, &bytes[1..]), Ok(2));
                session.finish(invalid).err()
            } else {
                session.submit(invalid, bytes.to_vec()).err()
            };
            assert_eq!(
                failure,
                Some(SourceSessionError::Input(SourceInputError::InvalidUtf8 {
                    valid_up_to: 1,
                    error_len,
                })),
            );
            assert_terminal_rejects_content(&mut session, invalid);
            assert_eq!(
                session.mark_unavailable(invalid, "读取失败".to_owned()),
                Err(SourceSessionError::VersionConflict { version: invalid }),
            );
            let content = session.content(FIRST_FILE).unwrap();
            assert_eq!(
                content.latest,
                FileContentStatus::InvalidUtf8 {
                    version: invalid,
                    valid_up_to: 1,
                    error_len
                },
            );
            assert!(Arc::ptr_eq(content.published.unwrap(), &old));
            let next = version(FIRST_FILE, 9);
            let recovered = session.submit(next, b"next".to_vec()).unwrap();
            assert_eq!(recovered.text(), "next");
            assert_published(&session, next, &recovered);
        }
    }
}

// @trace 8
/// 内容不可用保留原原因，结束同版接收，最近成功文本仍可查询。
#[test]
fn test_unavailable_replays_and_cancels_only_the_current_attempt() {
    let mut session = SourceSession::new(inventory(), 16);
    let initial = version(FIRST_FILE, 0);
    let published = version(FIRST_FILE, 1);
    let receiving = version(FIRST_FILE, 4);
    let reason = "读取失败\r\n原因由调用方提供";
    assert_eq!(session.mark_unavailable(initial, reason.to_owned()), Ok(()));
    let content = session.content(FIRST_FILE).unwrap();
    assert_eq!(
        content.latest,
        FileContentStatus::Unavailable {
            version: initial,
            reason
        }
    );
    assert!(content.published.is_none());

    let old = session.submit(published, b"valid".to_vec()).unwrap();
    assert_eq!(
        session.mark_unavailable(published, reason.to_owned()),
        Err(SourceSessionError::VersionConflict { version: published }),
    );
    assert_eq!(session.begin(receiving, Some(5)), Ok(()));
    assert_eq!(session.push_chunk(receiving, 0, b"par"), Ok(3));
    assert_eq!(
        session.mark_unavailable(receiving, reason.to_owned()),
        Ok(())
    );
    assert_eq!(
        session.mark_unavailable(receiving, reason.to_owned()),
        Ok(())
    );
    assert_eq!(
        session.mark_unavailable(receiving, "另一原因".to_owned()),
        Err(SourceSessionError::VersionConflict { version: receiving }),
    );
    assert_terminal_rejects_content(&mut session, receiving);
    let content = session.content(FIRST_FILE).unwrap();
    assert_eq!(
        content.latest,
        FileContentStatus::Unavailable {
            version: receiving,
            reason
        }
    );
    assert!(Arc::ptr_eq(content.published.unwrap(), &old));
}

// @trace 9
/// 错误显示提供文件标识（file ID）、修订号（revision）及下层错误，公开类型满足 `Send + Sync`。
#[test]
fn test_error_display_reports_versions_and_keeps_input_cause() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SourceSession>();
    assert_send_sync::<FileContent<'static>>();
    assert_send_sync::<FileContentStatus<'static>>();
    assert_send_sync::<SourceSessionError>();

    let requested = version(17, 23);
    let latest = version(17, 41);
    let stale = SourceSessionError::StaleVersion { requested, latest };
    let message = stale.to_string();
    assert!(message.contains("文件标识 17 的修订号 23"));
    assert!(message.contains("最新接纳的修订号 41"));
    assert!(stale.source().is_none());
    for error in [
        SourceSessionError::UnknownFile { file_id: 17 },
        SourceSessionError::NonRustFile { file_id: 17 },
    ] {
        assert!(error.to_string().contains("文件标识 17"));
    }
    for error in [
        SourceSessionError::NotReceiving { version: requested },
        SourceSessionError::VersionConflict { version: requested },
    ] {
        assert!(error.to_string().contains("文件标识 17 的修订号 23"));
    }
    let input = SourceSessionError::Input(SourceInputError::UnexpectedOffset {
        expected_offset: 23,
        offset: 41,
    });
    let cause = input
        .source()
        .unwrap()
        .downcast_ref::<SourceInputError>()
        .unwrap();
    assert_eq!(
        cause,
        &SourceInputError::UnexpectedOffset {
            expected_offset: 23,
            offset: 41
        }
    );
    assert_eq!(input.to_string(), cause.to_string());
}
