use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom, Write},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use uuid::Uuid;

pub const CHUNK_BYTES: u64 = 240;
pub const FRAME_SIZES: [u64; 3] = [CHUNK_BYTES, 480, 600];
const MAX_CHUNK_BYTES: usize = FRAME_SIZES[FRAME_SIZES.len() - 1] as usize;
pub const REPAIR_BATCH: usize = 2_048;
pub const PREFIX: &str = "MOLO1:";
pub const START_PREFIX: &str = "MOLOSTART:";

fn legacy_chunk_bytes() -> u64 {
    CHUNK_BYTES
}

fn is_legacy_chunk_bytes(size: &u64) -> bool {
    *size == CHUNK_BYTES
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
    pub repair: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(
        default = "legacy_chunk_bytes",
        skip_serializing_if = "is_legacy_chunk_bytes"
    )]
    pub chunk_bytes: u64,
}

impl Manifest {
    pub fn chunk_count(&self) -> u64 {
        self.bytes.div_ceil(self.chunk_bytes)
    }

    fn chunk_size(&self, index: u64) -> usize {
        (self.bytes - index * self.chunk_bytes).min(self.chunk_bytes) as usize
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            FRAME_SIZES.contains(&self.chunk_bytes),
            "Unsupported QR frame size"
        );
        ensure!(Uuid::parse_str(&self.id).is_ok(), "Invalid transfer ID");
        ensure!(
            self.sha256.len() == 64 && self.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid file checksum"
        );
        ensure!(
            !self.name.is_empty()
                && self.name.len() <= 255
                && !self.name.contains(['/', '\\', ':'])
                && !self.name.chars().any(char::is_control)
                && !matches!(self.name.as_str(), "." | ".."),
            "Invalid filename"
        );
        if let Some(repair) = &self.repair {
            ensure!(
                crate::local_link(repair).is_some(),
                "Invalid repair address"
            );
        }
        if let Some(host) = &self.host {
            ensure!(
                !host.is_empty() && host.len() <= 128 && !host.chars().any(char::is_control),
                "Invalid sender name"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum Frame {
    #[serde(rename = "m")]
    Manifest(Manifest),
    #[serde(rename = "c")]
    Chunk {
        id: String,
        index: u64,
        data: String,
    },
}

impl Frame {
    pub fn encode(&self) -> Result<String> {
        Ok(format!("{PREFIX}{}", serde_json::to_string(self)?))
    }

    pub fn decode(text: &str) -> Result<Self> {
        ensure!(text.len() <= 2_400, "QR frame is too large");
        let payload = text
            .strip_prefix(PREFIX)
            .ok_or_else(|| anyhow::anyhow!("Point the camera at a Molo Share transfer"))?;
        Ok(serde_json::from_str(payload)?)
    }
}

pub struct Broadcast {
    pub manifest: Manifest,
    input: Mutex<File>,
    started: AtomicBool,
}

impl Broadcast {
    pub fn new(
        name: String,
        mut file: File,
        origin: Option<String>,
        chunk_bytes: u64,
    ) -> Result<Self> {
        let metadata = file.metadata()?;
        ensure!(metadata.is_file(), "Choose a regular file");
        let id = Uuid::new_v4().simple().to_string();
        let repair = origin.map(|origin| format!("{origin}/s/{id}/"));
        let (size, checksum) = checksum(&mut file)?;
        ensure!(
            size == metadata.len(),
            "The file changed while preparing it"
        );
        let manifest = Manifest {
            id,
            name,
            bytes: size,
            sha256: checksum,
            repair,
            host: None,
            chunk_bytes,
        };
        manifest.validate()?;
        Ok(Self {
            manifest,
            input: Mutex::new(file),
            started: AtomicBool::new(false),
        })
    }

    pub fn with_host(mut self, host: &str) -> Self {
        let host: String = host
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(32)
            .collect();
        self.manifest.host = (!host.is_empty()).then_some(host);
        self
    }

    pub fn frames_per_loop(&self) -> u64 {
        let chunks = self.manifest.chunk_count();
        chunks + chunks.div_ceil(8).max(1)
    }

    pub fn setup_code(&self) -> Result<String> {
        Ok(format!(
            "{START_PREFIX}{}",
            serde_json::to_string(&self.manifest)?
        ))
    }

    pub fn started(&self) -> bool {
        self.started.load(Ordering::Relaxed)
    }

    pub fn start(&self) {
        self.started.store(true, Ordering::Relaxed);
    }

    pub fn payload_bytes_per_second(&self, fps: u32) -> u64 {
        // The loop includes manifest frames and the last chunk may be short.
        (u128::from(self.manifest.bytes) * u128::from(fps) / u128::from(self.frames_per_loop()))
            as u64
    }

    pub fn frame(&self, cursor: u64) -> Result<Frame> {
        let cursor = cursor % self.frames_per_loop();
        if cursor.is_multiple_of(9) {
            Ok(Frame::Manifest(self.manifest.clone()))
        } else {
            self.chunk(cursor - cursor / 9 - 1)
        }
    }

    fn chunk(&self, index: u64) -> Result<Frame> {
        ensure!(index < self.manifest.chunk_count(), "Unknown chunk");
        let mut bytes = [0; MAX_CHUNK_BYTES];
        let bytes = &mut bytes[..self.manifest.chunk_size(index)];
        let mut input = self.input.lock().unwrap();
        input.seek(SeekFrom::Start(index * self.manifest.chunk_bytes))?;
        input.read_exact(bytes)?;
        Ok(Frame::Chunk {
            id: self.manifest.id.clone(),
            index,
            data: BASE64.encode(bytes),
        })
    }

    pub fn repair(&self, indexes: &[u64]) -> Result<Vec<Frame>> {
        ensure!(
            indexes.len() <= REPAIR_BATCH,
            "Too many chunks in one request"
        );
        indexes.iter().map(|&index| self.chunk(index)).collect()
    }
}

pub fn decode_setup(code: &str) -> Result<Manifest> {
    ensure!(code.len() <= 2_400, "QR setup is too large");
    let payload = code
        .strip_prefix(START_PREFIX)
        .ok_or_else(|| anyhow::anyhow!("Point the camera at the start QR"))?;
    let manifest: Manifest = serde_json::from_str(payload)?;
    manifest.validate()?;
    Ok(manifest)
}

pub struct Receiver {
    manifest: Option<Manifest>,
    output: File,
    bitmap: File,
    received: u64,
    received_bytes: u64,
    first_missing: u64,
}

impl Receiver {
    pub fn new(output: File, bitmap: File) -> Self {
        Self {
            manifest: None,
            output,
            bitmap,
            received: 0,
            received_bytes: 0,
            first_missing: 0,
        }
    }

    pub fn manifest(&self) -> Option<&Manifest> {
        self.manifest.as_ref()
    }

    pub fn received(&self) -> u64 {
        self.received
    }

    pub fn received_bytes(&self) -> u64 {
        self.received_bytes
    }

    pub fn is_complete(&self) -> bool {
        self.manifest
            .as_ref()
            .is_some_and(|manifest| self.received == manifest.chunk_count())
    }

    pub fn accept(&mut self, frame: Frame) -> Result<()> {
        match frame {
            Frame::Manifest(manifest) => {
                if self.manifest.is_none() {
                    manifest.validate()?;
                    self.manifest = Some(manifest);
                }
            }
            Frame::Chunk { id, index, data } => {
                let Some(manifest) = self.manifest.as_ref().filter(|m| m.id == id) else {
                    return Ok(());
                };
                if index >= manifest.chunk_count() || index < self.first_missing {
                    return Ok(());
                }
                let byte_index = index / 8;
                let mask = 1 << (index % 8);
                let mut byte = [0];
                self.bitmap.seek(SeekFrom::Start(byte_index))?;
                if self.bitmap.read(&mut byte)? != 0 && byte[0] & mask != 0 {
                    return Ok(());
                }
                let decoded = BASE64.decode(data)?;
                ensure!(
                    decoded.len() == manifest.chunk_size(index),
                    "Unexpected chunk length"
                );
                self.output
                    .seek(SeekFrom::Start(index * manifest.chunk_bytes))?;
                self.output.write_all(&decoded)?;
                byte[0] |= mask;
                self.bitmap.seek(SeekFrom::Start(byte_index))?;
                self.bitmap.write_all(&byte)?;
                self.received += 1;
                self.received_bytes += decoded.len() as u64;
            }
        }
        Ok(())
    }

    pub fn missing(&mut self) -> Result<Vec<u64>> {
        let Some(manifest) = self.manifest.as_ref() else {
            return Ok(Vec::new());
        };
        let count = manifest.chunk_count();
        if self.received == count {
            return Ok(Vec::new());
        }

        // Scan only until the request is full. Unwritten bitmap space is implicitly zero.
        let mut index = self.first_missing;
        self.bitmap.seek(SeekFrom::Start(index / 8))?;
        let mut bitmap = BufReader::new(&mut self.bitmap);
        let mut missing = Vec::with_capacity(REPAIR_BATCH);
        let mut byte = [0];
        while index < count && missing.len() < REPAIR_BATCH {
            if bitmap.read(&mut byte)? == 0 {
                let remaining = (count - index).min((REPAIR_BATCH - missing.len()) as u64);
                missing.extend(index..index + remaining);
                break;
            }
            let end = (index / 8 * 8 + 8).min(count);
            while index < end && missing.len() < REPAIR_BATCH {
                if byte[0] & (1 << (index % 8)) == 0 {
                    missing.push(index);
                }
                index += 1;
            }
        }
        if let Some(&first) = missing.first() {
            self.first_missing = first;
        }
        Ok(missing)
    }

    pub fn verify(&mut self) -> Result<()> {
        let manifest = self
            .manifest
            .as_ref()
            .filter(|_| self.is_complete())
            .ok_or_else(|| anyhow::anyhow!("The transfer is still missing chunks"))?;
        self.output.flush()?;
        let (bytes, hash) = checksum(&mut self.output)?;
        ensure!(
            bytes == manifest.bytes && hash == manifest.sha256,
            "File verification failed. Restart the scan."
        );
        Ok(())
    }
}

fn checksum(input: &mut File) -> Result<(u64, String)> {
    input.rewind()?;
    let mut digest = Sha256::new();
    let bytes = std::io::copy(input, &mut digest)?;
    Ok((bytes, format!("{:x}", digest.finalize())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_frame_carries_sender_and_accepts_older_manifests() -> Result<()> {
        let broadcast =
            Broadcast::new("notes.txt".into(), tempfile::tempfile()?, None, CHUNK_BYTES)?;
        let legacy = broadcast.frame(0)?.encode()?;
        assert!(!legacy.contains("chunk_bytes"));
        assert!(matches!(
            Frame::decode(&legacy)?,
            Frame::Manifest(Manifest {
                host: None,
                chunk_bytes: CHUNK_BYTES,
                ..
            })
        ));
        let broadcast = broadcast.with_host("Sending phone");
        let setup = broadcast.setup_code()?;
        assert_eq!(decode_setup(&setup)?, broadcast.manifest);
        assert_eq!(broadcast.manifest.host.as_deref(), Some("Sending phone"));
        assert!(Frame::decode(&setup).is_err());
        assert!(decode_setup(&legacy).is_err());
        Ok(())
    }

    #[test]
    fn a_large_manifest_does_not_allocate_the_file_or_bitmap() -> Result<()> {
        let output = tempfile::tempfile()?;
        let bitmap = tempfile::tempfile()?;
        let mut receiver = Receiver::new(output.try_clone()?, bitmap.try_clone()?);
        receiver.accept(Frame::Manifest(Manifest {
            id: Uuid::new_v4().simple().to_string(),
            name: "large-file".into(),
            bytes: 8 * 1024_u64.pow(4),
            sha256: "0".repeat(64),
            repair: None,
            host: None,
            chunk_bytes: CHUNK_BYTES,
        }))?;
        assert_eq!(receiver.missing()?.len(), REPAIR_BATCH);
        assert_eq!(output.metadata()?.len(), 0);
        assert_eq!(bitmap.metadata()?.len(), 0);
        Ok(())
    }

    #[test]
    fn loop_repeats_and_repair_fills_only_missing_chunks() -> Result<()> {
        let cases = FRAME_SIZES.into_iter().flat_map(|chunk_bytes| {
            [0, 1, chunk_bytes * 8, chunk_bytes * 8 + 1, 2 * 1024 * 1024]
                .map(|size| (chunk_bytes, size))
        });
        for (chunk_bytes, size) in cases {
            let bytes: Vec<_> = (0..size).map(|n| (n % 256) as u8).collect();
            let mut source = tempfile::tempfile()?;
            source.write_all(&bytes)?;
            let broadcast = Broadcast::new("notes.txt".into(), source, None, chunk_bytes)?;
            let count = broadcast.frames_per_loop();
            if size == chunk_bytes * 8 {
                assert_eq!(broadcast.payload_bytes_per_second(30), size * 30 / 9);
                assert_eq!(broadcast.payload_bytes_per_second(60), size * 60 / 9);
            }
            assert_eq!(
                broadcast.frame(0)?.encode()?,
                broadcast.frame(count)?.encode()?
            );

            let mut receiver = Receiver::new(tempfile::tempfile()?, tempfile::tempfile()?);
            for index in 0..count {
                if index % 3 != 1 {
                    let frame = broadcast.frame(index)?.encode()?;
                    receiver.accept(Frame::decode(&frame)?)?;
                    receiver.accept(Frame::decode(&frame)?)?;
                }
            }
            while !receiver.is_complete() {
                let missing = receiver.missing()?;
                assert!(!missing.is_empty());
                for frame in broadcast.repair(&missing)? {
                    receiver.accept(frame)?;
                }
            }
            receiver.verify()?;
            assert_eq!(receiver.received_bytes(), size);
        }
        Ok(())
    }

    #[test]
    fn dense_frames_fit_in_the_android_repair_response_limit() -> Result<()> {
        let frame = Frame::Chunk {
            id: Uuid::new_v4().simple().to_string(),
            index: u64::MAX,
            data: BASE64.encode([0; MAX_CHUNK_BYTES]),
        };
        assert!(serde_json::to_vec(&vec![frame; REPAIR_BATCH])?.len() <= 2 * 1024 * 1024);
        Ok(())
    }
}
