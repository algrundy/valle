use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read};

const DEFAULT_BUFFER_SIZE: usize = 1024 * 1024;
const MAX_HEADER_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct WarcHeader {
    pub version: String,
    pub fields: HashMap<String, String>,
    pub content_length: u64,
}

#[derive(Debug, Clone)]
pub struct WarcRecord {
    pub object_key: String,
    pub ordinal: u64,
    pub offset: u64,
    pub length: u64,
    pub header: WarcHeader,
    pub body: Vec<u8>,
}

pub struct CountingBufReader<R> {
    inner: BufReader<R>,
    offset: u64,
}

impl<R: Read> CountingBufReader<R> {
    pub fn new(reader: R) -> Self {
        Self {
            inner: BufReader::with_capacity(DEFAULT_BUFFER_SIZE, reader),
            offset: 0,
        }
    }

    pub fn offset(&self) -> u64 {
        self.offset
    }

    pub fn read_until(&mut self, byte: u8, buf: &mut Vec<u8>) -> io::Result<usize> {
        let read = self.inner.read_until(byte, buf)?;
        self.offset += read as u64;
        Ok(read)
    }

    pub fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.inner.read_exact(buf)?;
        self.offset += buf.len() as u64;
        Ok(())
    }

    pub fn consume_if_starts_with(&mut self, needle: &[u8]) -> io::Result<bool> {
        let buf = self.inner.fill_buf()?;

        if !buf.starts_with(needle) {
            return Ok(false);
        }

        self.inner.consume(needle.len());
        self.offset += needle.len() as u64;

        Ok(true)
    }

    pub fn is_eof(&mut self) -> io::Result<bool> {
        Ok(self.inner.fill_buf()?.is_empty())
    }
}

pub struct WarcReader<R> {
    object_key: String,
    reader: CountingBufReader<R>,
    ordinal: u64,
}

impl<R: Read> WarcReader<R> {
    pub fn new(object_key: impl Into<String>, reader: R) -> Self {
        Self {
            object_key: object_key.into(),
            reader: CountingBufReader::new(reader),
            ordinal: 0,
        }
    }

    pub fn next_record(&mut self) -> io::Result<Option<WarcRecord>> {
        let record_offset = self.reader.offset();

        let Some(header_bytes) = self.read_header_block()? else {
            return Ok(None);
        };

        let header = parse_header(&header_bytes)?;

        let mut body = vec![0u8; header.content_length as usize];
        self.reader.read_exact(&mut body)?;

        self.consume_inter_record_whitespace()?;

        let record_end = self.reader.offset();
        let length = record_end - record_offset;

        let record = WarcRecord {
            object_key: self.object_key.clone(),
            ordinal: self.ordinal,
            offset: record_offset,
            length,
            header,
            body,
        };

        self.ordinal += 1;

        Ok(Some(record))
    }

    fn read_header_block(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut buf = Vec::with_capacity(16 * 1024);

        loop {
            let before = buf.len();
            let read = self.reader.read_until(b'\n', &mut buf)?;

            if read == 0 {
                if buf.is_empty() {
                    return Ok(None);
                }

                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "unexpected EOF while reading WARC header",
                ));
            }

            if buf.len() > MAX_HEADER_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "WARC header exceeded maximum size",
                ));
            }

            let line = &buf[before..];

            if line == b"\r\n" || line == b"\n" {
                return Ok(Some(buf));
            }
        }
    }

    fn consume_inter_record_whitespace(&mut self) -> io::Result<()> {
        loop {
            if self.reader.is_eof()? {
                return Ok(());
            }

            if self.reader.consume_if_starts_with(b"\r\n")? {
                continue;
            }

            if self.reader.consume_if_starts_with(b"\n")? {
                continue;
            }

            return Ok(());
        }
    }
}

pub fn parse_header(bytes: &[u8]) -> io::Result<WarcHeader> {
    let text = std::str::from_utf8(bytes).map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("WARC header was not UTF-8: {err}"),
        )
    })?;

    let mut lines = text.lines();

    let version = lines
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing WARC version"))?
        .trim()
        .to_string();

    if !version.starts_with("WARC/") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid WARC version line: {version}"),
        ));
    }

    let mut fields = HashMap::new();

    for line in lines {
        let line = line.trim_end();

        if line.is_empty() {
            break;
        }

        let Some((name, value)) = line.split_once(':') else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid WARC header line: {line}"),
            ));
        };

        fields.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
    }

    let content_length = fields
        .get("content-length")
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length"))?
        .parse::<u64>()
        .map_err(|err| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid Content-Length: {err}"),
            )
        })?;

    Ok(WarcHeader {
        version,
        fields,
        content_length,
    })
}

impl WarcHeader {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.fields
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn warc_type(&self) -> Option<&str> {
        self.get("warc-type")
    }

    pub fn target_uri(&self) -> Option<&str> {
        self.get("warc-target-uri")
    }

    pub fn warc_date(&self) -> Option<&str> {
        self.get("warc-date")
    }

    pub fn record_id(&self) -> Option<&str> {
        self.get("warc-record-id")
    }

    pub fn block_digest(&self) -> Option<&str> {
        self.get("warc-block-digest")
    }

    pub fn payload_digest(&self) -> Option<&str> {
        self.get("warc-payload-digest")
    }

    pub fn content_type(&self) -> Option<&str> {
        self.get("content-type")
    }
}
