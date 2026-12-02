# pi-rust-outline

本库的目标是生成和比较 Rust 源码的具体语法树（CST）和模块大纲（module outline）。当前版本提供整文件接收、分块接收、UTF-8 编码（encoding）校验和源码位置（source span）读取。

目标平台为 Linux、Windows 和 `wasm32-unknown-unknown`。本库使用 Rust 2021。源码输入已使用默认工具链（toolchain）的 `rustc 1.99.0-nightly (eff8269f7)`，在 Linux、Windows 原生环境和浏览器专用工作线程（Dedicated Web Worker）通过运行测试。最低支持 Rust 版本（MSRV）随发布验证（release verification）确定。

## 使用前须了解的术语

- 文件版本（file version）用 `source::FileVersion` 表示，含文件标识（file ID）和修订号（revision）。调用方在自己的会话（session）内分配，两个值都可为零。同一身份对应同一份已完成源码。
- 源码文本（source text）用 `source::SourceText` 表示，保留全部原始字节，包括字节顺序标记（BOM）、CRLF 和解释器声明（shebang）。用 `version()` 取得文件版本（file version），用 `text()` 借用原文。
- 源码位置（source span）用 `source::SourceSpan` 表示，记录文件版本（file version）与原始 UTF-8 的起始字节（start byte）、结束字节（end byte）。两端位于字符边界，范围含起点、不含终点。

## Cargo 功能开关（feature）

默认构建提供下文全部接口（API）。当前 Cargo 功能开关（feature）列表为空。

## 接收源码

已经持有完整字节时，调用 `SourceText::from_bytes(version, bytes, byte_limit)`。该方法取得 `Vec<u8>` 的所有权（ownership），先校验字节上限（byte limit），再校验 UTF-8 编码（encoding）。字节上限（byte limit）为零时可以接收空文件。

分块接收时，先调用 `source::FileInput::begin` 并选择可选的声明长度（declared length）和字节上限（byte limit）。从偏移零开始，`push_chunk` 每次返回下一块的追加偏移。完全落在已接收范围内且字节相同的块可以重放（replay）。不同文件版本（file version）各自建立接收对象，可交错提交。用 `version()` 查询文件版本（file version），用 `received_bytes()` 查询当前长度。

若 `finish` 返回尚未收齐（incomplete），可补块后重试。长度符合后，无论编码（encoding）校验成功或失败，接收对象都进入已结束（closed）状态。调用方可以释放（drop）接收对象，中止本次接收。

源码输入错误（source input error）用 `source::SourceInputError` 分类。非预期偏移（unexpected offset）给出下一块新增内容的起点，重放冲突（replay conflict）给出首个不同的字节。超过字节上限（byte limit exceeded）、超过声明长度（declared length exceeded）或内存预留失败（allocation failed）时保留此前收到的字节。无效 UTF-8（invalid UTF-8）用 `valid_up_to` 标出起始偏移，`error_len` 为 `None` 表示文件尾处字符不完整。

## 按位置读取源码

`SourceText::span` 校验范围和两个 UTF-8 字符边界，支持文件尾的空范围。在 `SourceSpan` 上用 `version()`、`start_byte()` 和 `end_byte()` 读取身份和端点。用 `SourceText::slice` 从同一文件版本（file version）借用这个范围的原文。范围无效或版本不符时会得到 `None`。

下面把 8 字节的 `"// 中\r\n"` 从第 4 字节偏移处切成两块。在第二块到达前，`finish` 会报告尚未收齐（incomplete）。收齐后用 `[3, 6)` 读取“中”。

```rust
use pi_rust_outline::source::{FileInput, FileVersion, SourceInputError};

fn main() -> Result<(), SourceInputError> {
    let version = FileVersion {
        file_id: 1,
        revision: 0,
    };
    let bytes = "// 中\r\n".as_bytes();
    let mut input = FileInput::begin(version, Some(8), 8)?;

    // 这一块在 UTF-8 字符“中”的内部结束。
    let next_offset = input.push_chunk(0, &bytes[..4])?;
    assert_eq!(
        input.finish().err(),
        Some(SourceInputError::Incomplete {
            expected_bytes: 8,
            received_bytes: 4,
        }),
    );

    // 用上一块返回的偏移继续接收，再借用源码位置（source span）对应的文本。
    input.push_chunk(next_offset, &bytes[next_offset as usize..])?;
    let source = input.finish()?;
    let span = source.span(3, 6).expect("“中”在原文中的字节范围");
    assert_eq!(source.slice(span), Some("中"));
    Ok(())
}
```
