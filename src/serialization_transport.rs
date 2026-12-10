use flate2::{bufread::GzDecoder, write::GzEncoder, Compression};
use std::io::{Read, Write};

const TRANSPORT_MAGIC: &[u8; 4] = b"PIRO";
const TRANSPORT_VERSION: u8 = 1;
const TRANSPORT_PLAIN: u8 = 0;
const TRANSPORT_GZIP: u8 = 1;

impl CompressLevel {
    fn new_inner(level: u8) -> pi_result::Result<Self> {
        if level <= 9 {
            Ok(Self(level))
        } else {
            Err(Report::new(ErrorKind::InvalidInput)
                .attach(format!("gzip 压缩级别须为 0 到 9，收到 {level}")))
        }
    }
}

impl JsonCodec {
    fn pack_transport_inner(
        &self,
        payload: &[u8],
        compress: Option<CompressLevel>,
        limit: u32,
    ) -> pi_result::Result<Vec<u8>> {
        let mut output = BoundedOutput {
            bytes: Vec::new(),
            limit: limit as usize,
            exceeded: false,
        };
        let result = self.write_transport(&mut output, payload, compress);
        if output.exceeded {
            return Err(transport_limit("transport_packet"));
        }
        result.map_err(|error| Report::new(error).change_context(ErrorKind::Io))?;
        Ok(output.bytes)
    }

    fn write_transport(
        &self,
        output: &mut dyn io::Write,
        payload: &[u8],
        compress: Option<CompressLevel>,
    ) -> io::Result<()> {
        let coding = if compress.is_some() {
            TRANSPORT_GZIP
        } else {
            TRANSPORT_PLAIN
        };
        output.write_all(TRANSPORT_MAGIC)?;
        output.write_all(&[TRANSPORT_VERSION, coding])?;
        if let Some(level) = compress {
            let mut encoder = GzEncoder::new(output, Compression::new(u32::from(level.0)));
            encoder.write_all(payload)?;
            encoder.finish()?;
            Ok(())
        } else {
            output.write_all(payload)
        }
    }

    fn unpack_transport_inner<'a>(
        &self,
        input: &'a [u8],
        limit: u32,
    ) -> pi_result::Result<Cow<'a, [u8]>> {
        if input.len() > limit as usize {
            return Err(transport_limit("transport_packet"));
        }
        let (header, payload) = input
            .split_first_chunk::<6>()
            .ok_or_else(|| Report::new(ErrorKind::Corrupted).attach("传输包头不完整"))?;
        if &header[..4] != TRANSPORT_MAGIC {
            return Err(Report::new(ErrorKind::Corrupted).attach("传输包标记无效"));
        }
        if header[4] != TRANSPORT_VERSION {
            return Err(Report::new(ErrorKind::Unsupported)
                .attach(format!("传输格式版本 {} 不受支持", header[4])));
        }
        match header[5] {
            TRANSPORT_PLAIN => Ok(Cow::Borrowed(payload)),
            TRANSPORT_GZIP => {
                // 额外读取一个字节能区分恰好达到限额和超过限额。
                let mut decoder = GzDecoder::new(payload);
                let mut decoded = Vec::new();
                (&mut decoder)
                    .take(u64::from(limit) + 1)
                    .read_to_end(&mut decoded)
                    .map_err(|error| Report::new(error).change_context(ErrorKind::Corrupted))?;
                if decoded.len() > limit as usize {
                    return Err(transport_limit("transport_decoded_json"));
                }
                if !decoder.get_ref().is_empty() {
                    return Err(
                        Report::new(ErrorKind::Corrupted).attach("gzip 载荷末尾存在多余字节")
                    );
                }
                Ok(Cow::Owned(decoded))
            }
            coding => Err(Report::new(ErrorKind::Unsupported)
                .attach(format!("传输压缩方式 {coding} 不受支持"))),
        }
    }
}

fn transport_limit(stage: &'static str) -> pi_result::Error {
    patch_error(ArchiveError::Limit(ArchiveLimit::EncodedBytes)).attach(Stage(stage))
}

fn transport_codec_error(
    error: CodecError<serde_json::Error>,
    kind: ErrorKind,
) -> pi_result::Error {
    match error {
        CodecError::Archive(error) => patch_error(error),
        CodecError::Codec(error) => Report::new(error).change_context(kind),
    }
}
