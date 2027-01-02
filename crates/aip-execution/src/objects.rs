//! Streaming object storage with opaque identifiers.
//!
//! The local backend writes into one canonicalized directory and publishes
//! completed objects by atomically renaming a staging directory. S3-compatible
//! clients receive bounded-lifetime SigV4 URLs for data transfer.

use reqwest::{Method, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const COPY_BUFFER: usize = 64 * 1024;
const DEFAULT_MAX_BYTES: u64 = 5 * 1024 * 1024 * 1024;
const DEFAULT_MAX_OWNER_BYTES: u64 = 10 * 1024 * 1024 * 1024;
const DEFAULT_MAX_OBJECTS: usize = 1000;
pub const MAX_S3_OBJECT_BYTES: u64 = 5 * 1024 * 1024 * 1024;
pub const MAX_S3_PART_BYTES: u64 = 5 * 1024 * 1024 * 1024;
const MAX_PRESIGN_SECONDS: u64 = 604_800;
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

#[derive(Debug)]
pub enum Error {
    InvalidConfig,
    InvalidKey,
    InvalidMetadata,
    TooLarge,
    QuotaExceeded,
    Capacity,
    UnsafeObjectPath,
    NotFound,
    InvalidMultipart,
    /// The store answered 401 or 403: the credential is missing, expired, revoked or not allowed this action. Distinct from
    /// `Http` so an operator (and the object ledger) can tell a permission problem from an outage; never a reason to retry blindly.
    AccessDenied,
    Io(io::Error),
    Http(String),
    Protocol(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// Public object identifier. It is always a generated or validated UUID and
/// never contains a caller-controlled path.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ObjectKey(Uuid);

impl ObjectKey {
    pub fn parse(value: &str) -> Result<Self, Error> {
        let id = Uuid::parse_str(value).map_err(|_| Error::InvalidKey)?;
        if id.to_string() != value.to_ascii_lowercase() {
            return Err(Error::InvalidKey);
        }
        Ok(Self(id))
    }
    pub fn as_str(&self) -> String {
        self.0.to_string()
    }
    pub fn generate() -> Self {
        Self(Uuid::new_v4())
    }
    fn new() -> Self {
        Self::generate()
    }
}
impl fmt::Display for ObjectKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectMetadata {
    pub size: u64,
    /// Lowercase hexadecimal SHA-256, also used as the local ETag.
    pub etag: String,
    pub content_type: String,
}

#[derive(Clone, Debug)]
/// Local filesystem storage. Configure `root` as a directory writable only by
/// the service account. Object operations stay relative to an open root handle
/// so replacing the configured pathname cannot redirect active stores.
pub struct LocalConfig {
    root: PathBuf,
    max_bytes: u64,
    max_owner_bytes: u64,
    max_objects: usize,
}
impl LocalConfig {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into(), max_bytes: DEFAULT_MAX_BYTES, max_owner_bytes: DEFAULT_MAX_OWNER_BYTES, max_objects: DEFAULT_MAX_OBJECTS }
    }
    pub fn with_max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = max_bytes;
        self
    }
    pub fn with_owner_quota(mut self, max_total_bytes: u64, max_objects: usize) -> Self {
        self.max_owner_bytes = max_total_bytes;
        self.max_objects = max_objects;
        self
    }
}

#[derive(Clone, Debug)]
pub struct LocalStore {
    root: PathBuf,
    root_dir: std::sync::Arc<File>,
    max_bytes: u64,
    max_owner_bytes: u64,
    max_objects: usize,
}
impl LocalStore {
    pub fn new(config: LocalConfig) -> Result<Self, Error> {
        if config.max_bytes == 0 || config.max_owner_bytes == 0 || config.max_objects == 0 {
            return Err(Error::InvalidConfig);
        }
        fs::create_dir_all(&config.root)?;
        let root = fs::canonicalize(&config.root)?;
        if !fs::metadata(&root)?.is_dir() {
            return Err(Error::InvalidConfig);
        }
        let root_dir = std::sync::Arc::new(open_directory(&root)?);
        set_private_dir_handle(&root_dir)?;
        ensure_quota_lock(&root_dir)?;
        Ok(Self { root, root_dir, max_bytes: config.max_bytes, max_owner_bytes: config.max_owner_bytes, max_objects: config.max_objects })
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Creates a storage namespace for a trusted principal identifier. The
    /// identifier itself is hashed so it never appears in the filesystem path.
    pub fn for_owner(&self, owner: &str) -> Result<Self, Error> {
        if owner.is_empty() || owner.len() > 2048 || owner.chars().any(char::is_control) {
            return Err(Error::InvalidConfig);
        }
        let namespace = hex(&Sha256::digest(owner.as_bytes()));
        create_directory_at(&self.root_dir, &namespace)?;
        let root_dir = std::sync::Arc::new(open_directory_at(&self.root_dir, &namespace)?);
        set_private_dir_handle(&root_dir)?;
        ensure_quota_lock(&root_dir)?;
        Ok(Self {
            root: self.root.join(namespace),
            root_dir,
            max_bytes: self.max_bytes,
            max_owner_bytes: self.max_owner_bytes,
            max_objects: self.max_objects,
        })
    }

    /// Streams into an unpublished staging directory and returns an opaque key
    /// only after all bytes and metadata have been flushed and atomically moved.
    pub fn put<R: Read>(&self, mut reader: R, content_type: &str) -> Result<(ObjectKey, ObjectMetadata), Error> {
        let mut upload = self.begin_upload(content_type)?;
        let mut buffer = [0u8; COPY_BUFFER];
        loop {
            let n = reader.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            upload.write_chunk(&buffer[..n])?;
        }
        upload.finish()
    }

    /// Starts a bounded streaming upload. Keep calls off async executor threads;
    /// the object can be written from a `spawn_blocking` task.
    pub fn begin_upload(&self, content_type: &str) -> Result<LocalUpload, Error> {
        if !valid_content_type(content_type) {
            return Err(Error::InvalidMetadata);
        }
        let key = ObjectKey::new();
        let stage = format!(".stage-{}", Uuid::new_v4());
        let quota_lock = acquire_quota_lock(&self.root_dir)?;
        let usage = self.scan_usage()?;
        if usage.objects >= self.max_objects {
            return Err(Error::QuotaExceeded);
        }
        create_directory_at(&self.root_dir, &stage)?;
        let stage_dir = match open_directory_at(&self.root_dir, &stage) {
            Ok(directory) => std::sync::Arc::new(directory),
            Err(error) => {
                let _ = unlink_directory_at(&self.root_dir, &stage);
                return Err(error.into());
            }
        };
        if let Err(error) = set_private_dir_handle(&stage_dir) {
            let _ = unlink_directory_at(&self.root_dir, &stage);
            return Err(error);
        }
        let output = match create_private_file_at(&stage_dir, "data") {
            Ok(file) => file,
            Err(error) => {
                let _ = unlink_directory_at(&self.root_dir, &stage);
                return Err(error);
            }
        };
        Ok(LocalUpload {
            root_dir: self.root_dir.clone(),
            stage_dir,
            quota_lock: Some(quota_lock),
            committed_bytes: usage.bytes,
            max_owner_bytes: self.max_owner_bytes,
            stage,
            key,
            content_type: content_type.to_owned(),
            max_bytes: self.max_bytes,
            size: 0,
            hash: Sha256::new(),
            output: Some(output),
            too_large: false,
            committed: false,
        })
    }

    /// Copies an object to the supplied writer with a fixed 64 KiB buffer.
    pub fn get<W: Write>(&self, key: &ObjectKey, mut writer: W) -> Result<ObjectMetadata, Error> {
        let (mut input, metadata) = self.open(key)?;
        let mut buffer = [0u8; COPY_BUFFER];
        loop {
            let n = input.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            writer.write_all(&buffer[..n])?;
        }
        Ok(metadata)
    }

    /// Opens a checked object file so async hosts can wrap it in their runtime's
    /// file type and stream it without buffering the object in memory.
    pub fn open(&self, key: &ObjectKey) -> Result<(File, ObjectMetadata), Error> {
        let directory = self.open_object_dir(key)?;
        let input = open_regular_at(&directory, "data")?;
        let metadata_file = open_regular_at(&directory, "metadata.json")?;
        let metadata = read_metadata_file(metadata_file)?;
        if input.metadata()?.len() != metadata.size {
            return Err(Error::Protocol("object metadata size mismatch".into()));
        }
        Ok((input, metadata))
    }

    pub fn stat(&self, key: &ObjectKey) -> Result<Option<ObjectMetadata>, Error> {
        let directory = match self.open_object_dir(key) {
            Ok(directory) => directory,
            Err(Error::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        let metadata_file = open_regular_at(&directory, "metadata.json")?;
        let metadata = read_metadata_file(metadata_file)?;
        let data = open_regular_at(&directory, "data")?;
        if data.metadata()?.len() != metadata.size {
            return Err(Error::Protocol("object metadata size mismatch".into()));
        }
        Ok(Some(metadata))
    }

    pub fn delete(&self, key: &ObjectKey) -> Result<bool, Error> {
        let _quota_lock = acquire_quota_lock(&self.root_dir)?;
        self.delete_locked(key)
    }

    /// Caller holds this namespace's quota lock. Erase uses the same deletion
    /// routine without reacquiring its already-held nonblocking lock.
    fn delete_locked(&self, key: &ObjectKey) -> Result<bool, Error> {
        let name = key.as_str();
        let directory = match open_directory_at(&self.root_dir, &name) {
            Ok(directory) => directory,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::NotADirectory || error.raw_os_error() == Some(libc::ELOOP) => {
                return Err(Error::UnsafeObjectPath);
            }
            Err(error) => return Err(error.into()),
        };
        drop(directory);
        for entry in ["data", "metadata.json"] {
            unlink_file_at(&self.root_dir, &name, entry)?;
        }
        unlink_directory_at(&self.root_dir, &name)?;
        self.root_dir.sync_all()?;
        Ok(true)
    }
    /// Removes every object and every abandoned staging directory of one owner (SEC-14 erase). Returns how many objects were removed.
    /// The owner's namespace directory itself stays: it is a hash and holds nothing personal once emptied. An entry that is neither an
    /// object nor this store's own staging directory stops the erase with `UnsafeObjectPath` instead of being guessed at.
    pub fn erase_owner(&self, owner: &str) -> Result<usize, Error> {
        self.erase_owner_after_list(owner, || {})
    }

    // The private callback allows a deterministic regression at the exact
    // enumeration/deletion boundary; production uses the same path with a no-op.
    fn erase_owner_after_list(&self, owner: &str, after_list: impl FnOnce()) -> Result<usize, Error> {
        if owner.is_empty() || owner.len() > 2048 || owner.chars().any(char::is_control) {
            return Err(Error::InvalidConfig);
        }
        let namespace = hex(&Sha256::digest(owner.as_bytes()));
        let directory = match open_directory_at(&self.root_dir, &namespace) {
            Ok(directory) => directory,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) if error.kind() == io::ErrorKind::NotADirectory || error.raw_os_error() == Some(libc::ELOOP) => {
                return Err(Error::UnsafeObjectPath);
            }
            Err(error) => return Err(error.into()),
        };
        let scoped = Self {
            root: self.root.join(&namespace),
            root_dir: std::sync::Arc::new(directory),
            max_bytes: self.max_bytes,
            max_owner_bytes: self.max_owner_bytes,
            max_objects: self.max_objects,
        };
        // An upload holds this lock until the staging directory is renamed
        // (or discarded). Listing before taking it can remember a stage that
        // becomes a committed object before deletion, then report false success.
        // A busy namespace retains the existing retryable Capacity refusal.
        let _quota_lock = acquire_quota_lock(&scoped.root_dir)?;
        let names = directory_names(&scoped.root_dir, usize::MAX)?;
        after_list();

        // Classify names before removing anything. A lookalike staging path or
        // a noncanonical object directory is not proof that this store owns it.
        let mut stages = Vec::new();
        let mut keys = Vec::new();
        for name in names {
            if name == ".quota-lock" {
                continue;
            }
            if generated_stage_name(&name)? {
                stages.push(name);
                continue;
            }
            let key = ObjectKey::parse(&name).map_err(|_| Error::UnsafeObjectPath)?;
            if key.as_str() != name {
                return Err(Error::UnsafeObjectPath);
            }
            keys.push(key);
        }
        for stage in stages {
            unlink_directory_at(&scoped.root_dir, &stage)?;
        }
        let mut removed = 0;
        for key in keys {
            if scoped.delete_locked(&key)? {
                removed += 1;
            }
        }
        // Stage-only erasures must also persist the directory removals before
        // their caller records a successful target.
        scoped.root_dir.sync_all()?;
        Ok(removed)
    }

    fn scan_usage(&self) -> Result<Usage, Error> {
        let mut usage = Usage::default();
        let names = directory_names(&self.root_dir, self.max_objects.saturating_add(16))?;
        for name in names {
            if name == ".quota-lock" {
                continue;
            }
            if generated_stage_name(&name)? {
                unlink_directory_at(&self.root_dir, &name)?;
                continue;
            }
            let key = ObjectKey::parse(&name).map_err(|_| Error::UnsafeObjectPath)?;
            let directory = self.open_object_dir(&key)?;
            let metadata_file = open_regular_at(&directory, "metadata.json")?;
            let metadata = read_metadata_file(metadata_file)?;
            let data = open_regular_at(&directory, "data")?;
            if data.metadata()?.len() != metadata.size {
                return Err(Error::Protocol("object metadata size mismatch".into()));
            }
            usage.bytes = usage.bytes.checked_add(metadata.size).ok_or(Error::QuotaExceeded)?;
            usage.objects = usage.objects.checked_add(1).ok_or(Error::QuotaExceeded)?;
            if usage.bytes > self.max_owner_bytes || usage.objects > self.max_objects {
                return Err(Error::QuotaExceeded);
            }
        }
        Ok(usage)
    }
    fn open_object_dir(&self, key: &ObjectKey) -> Result<File, Error> {
        open_directory_at(&self.root_dir, &key.as_str()).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                Error::NotFound
            } else if error.kind() == io::ErrorKind::NotADirectory
                || error.kind() == io::ErrorKind::PermissionDenied
                || error.raw_os_error() == Some(libc::ELOOP)
            {
                Error::UnsafeObjectPath
            } else {
                Error::Io(error)
            }
        })
    }
}

#[derive(Default)]
struct Usage {
    bytes: u64,
    objects: usize,
}

/// An unpublished object upload. Dropping it removes its staging directory.
pub struct LocalUpload {
    root_dir: std::sync::Arc<File>,
    stage_dir: std::sync::Arc<File>,
    quota_lock: Option<File>,
    committed_bytes: u64,
    max_owner_bytes: u64,
    stage: String,
    key: ObjectKey,
    content_type: String,
    max_bytes: u64,
    size: u64,
    hash: Sha256,
    output: Option<File>,
    too_large: bool,
    committed: bool,
}

impl LocalUpload {
    pub fn key(&self) -> &ObjectKey {
        &self.key
    }
    pub fn size(&self) -> u64 {
        self.size
    }
    pub fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let new_size = self.size.checked_add(bytes.len() as u64).ok_or(Error::TooLarge)?;
        if new_size > self.max_bytes {
            self.too_large = true;
            return Err(Error::TooLarge);
        }
        if self.committed_bytes.checked_add(new_size).is_none_or(|total| total > self.max_owner_bytes) {
            self.too_large = true;
            return Err(Error::QuotaExceeded);
        }
        self.output.as_mut().ok_or(Error::InvalidConfig)?.write_all(bytes)?;
        self.hash.update(bytes);
        self.size = new_size;
        Ok(())
    }
    pub fn finish(mut self) -> Result<(ObjectKey, ObjectMetadata), Error> {
        if self.too_large {
            return Err(Error::TooLarge);
        }
        let mut output = self.output.take().ok_or(Error::InvalidConfig)?;
        output.flush()?;
        output.sync_all()?;
        let metadata = ObjectMetadata { size: self.size, etag: hex(&self.hash.clone().finalize()), content_type: self.content_type.clone() };
        let mut meta = create_private_file_at(&self.stage_dir, "metadata.json")?;
        serde_json::to_writer(&mut meta, &metadata).map_err(|e| Error::Protocol(e.to_string()))?;
        meta.sync_all()?;
        rename_at(&self.root_dir, &self.stage, &self.key.as_str())?;
        self.committed = true;
        self.root_dir.sync_all()?;
        self.quota_lock.take();
        Ok((self.key.clone(), metadata))
    }
}
impl Write for LocalUpload {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.write_chunk(buf) {
            Ok(()) => Ok(buf.len()),
            Err(Error::TooLarge) => Err(io::Error::new(io::ErrorKind::FileTooLarge, "object size limit exceeded")),
            Err(error) => Err(io::Error::other(error.to_string())),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.output.as_mut().ok_or_else(|| io::Error::other("upload is finalized"))?.flush()
    }
}
impl Drop for LocalUpload {
    fn drop(&mut self) {
        if !self.committed {
            let _ = unlink_directory_at(&self.root_dir, &self.stage);
        }
    }
}

/// Adapter boundary for custom local or network storage providers. Implementors
/// receive streams instead of whole object buffers.
pub trait ObjectBackend: Send + Sync {
    fn put(&self, reader: &mut dyn Read, content_type: &str) -> Result<(ObjectKey, ObjectMetadata), Error>;
    fn get(&self, key: &ObjectKey, writer: &mut dyn Write) -> Result<ObjectMetadata, Error>;
    fn stat(&self, key: &ObjectKey) -> Result<Option<ObjectMetadata>, Error>;
    fn delete(&self, key: &ObjectKey) -> Result<bool, Error>;
}
impl ObjectBackend for LocalStore {
    fn put(&self, reader: &mut dyn Read, content_type: &str) -> Result<(ObjectKey, ObjectMetadata), Error> {
        LocalStore::put(self, reader, content_type)
    }
    fn get(&self, key: &ObjectKey, writer: &mut dyn Write) -> Result<ObjectMetadata, Error> {
        LocalStore::get(self, key, writer)
    }
    fn stat(&self, key: &ObjectKey) -> Result<Option<ObjectMetadata>, Error> {
        LocalStore::stat(self, key)
    }
    fn delete(&self, key: &ObjectKey) -> Result<bool, Error> {
        LocalStore::delete(self, key)
    }
}

#[derive(Clone)]
pub struct S3Config {
    endpoint: String,
    bucket: String,
    region: String,
    access_key: String,
    secret_key: String,
    session_token: Option<String>,
    root_certificates_pem: Vec<Vec<u8>>,
    max_owner_bytes: u64,
    max_objects: usize,
}
impl S3Config {
    pub fn new(
        endpoint: impl Into<String>,
        bucket: impl Into<String>,
        region: impl Into<String>,
        access_key: impl Into<String>,
        secret_key: impl Into<String>,
    ) -> Self {
        Self {
            endpoint: endpoint.into(),
            bucket: bucket.into(),
            region: region.into(),
            access_key: access_key.into(),
            secret_key: secret_key.into(),
            session_token: None,
            root_certificates_pem: Vec::new(),
            max_owner_bytes: DEFAULT_MAX_OWNER_BYTES,
            max_objects: DEFAULT_MAX_OBJECTS,
        }
    }

    /// Per-owner ceiling on reserved plus stored bytes and on object count. The server enforces it through the
    /// object ledger because S3 transfers never pass through it.
    pub fn with_owner_quota(mut self, max_total_bytes: u64, max_objects: usize) -> Self {
        self.max_owner_bytes = max_total_bytes;
        self.max_objects = max_objects;
        self
    }

    pub fn with_session_token(mut self, token: impl Into<String>) -> Self {
        self.session_token = Some(token.into());
        self
    }

    /// Adds a PEM trust anchor while preserving normal certificate validation.
    /// This supports private S3-compatible endpoints with an explicitly trusted
    /// CA; it does not disable hostname or chain verification.
    pub fn with_root_certificate_pem(mut self, certificate: &[u8]) -> Self {
        self.root_certificates_pem.push(certificate.to_vec());
        self
    }
}

#[derive(Clone)]
pub struct S3Store {
    config: S3Config,
    endpoint: Url,
    client: reqwest::Client,
    owner_prefix: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultipartUpload {
    pub key: ObjectKey,
    pub upload_id: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedPart {
    pub number: u16,
    pub etag: String,
}

impl S3Store {
    pub fn new(config: S3Config) -> Result<Self, Error> {
        let endpoint = Url::parse(&config.endpoint).map_err(|_| Error::InvalidConfig)?;
        if endpoint.scheme() != "https"
            || endpoint.host_str().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || !valid_bucket(&config.bucket)
            || !valid_segment(&config.region)
            || config.access_key.is_empty()
            || config.secret_key.is_empty()
            || config.access_key.contains(':')
            || config.access_key.chars().any(char::is_control)
            || config.secret_key.chars().any(char::is_control)
            || config.session_token.as_ref().is_some_and(|v| v.is_empty() || v.chars().any(char::is_control))
            || config.max_owner_bytes == 0
            || config.max_objects == 0
        {
            return Err(Error::InvalidConfig);
        }
        let mut builder = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            // Multipart initiation/completion is a remote mutation, not
            // a transport retry opportunity. Preserve ambiguous outcomes.
            .retry(reqwest::retry::never())
            .no_proxy()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .timeout(std::time::Duration::from_secs(30));
        for certificate_bundle in &config.root_certificates_pem {
            validate_certificate_pem_bundle(certificate_bundle)?;
            let certificates = reqwest::Certificate::from_pem_bundle(certificate_bundle).map_err(|_| Error::InvalidConfig)?;
            if certificates.is_empty() {
                return Err(Error::InvalidConfig);
            }
            for certificate in certificates {
                builder = builder.add_root_certificate(certificate);
            }
        }
        let client = builder.build().map_err(|e| Error::Http(e.to_string()))?;
        Ok(Self { config, endpoint, client, owner_prefix: None })
    }

    /// The HTTP client presigned transfers are tested with: same trust anchors, no proxy, no redirects.
    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.client
    }

    /// Returns an owner-scoped view. The caller's principal identifier is
    /// hashed before it becomes part of the object path.
    pub fn for_owner(&self, owner: &str) -> Result<Self, Error> {
        let prefix = owner_prefix(owner)?;
        let mut scoped = self.clone();
        scoped.owner_prefix = Some(prefix);
        Ok(scoped)
    }

    /// Starts a multipart upload. Credentials are supplied at construction and
    /// used only by the server side request; they are never returned.
    pub async fn create_multipart(&self, content_type: &str) -> Result<MultipartUpload, Error> {
        self.create_multipart_for_key(ObjectKey::new(), content_type).await
    }

    /// Initiates an upload at the fresh server-generated key admitted by the
    /// ledger. The caller must not use this to replace an existing upload.
    pub async fn create_multipart_for_key(&self, key: ObjectKey, content_type: &str) -> Result<MultipartUpload, Error> {
        if !valid_content_type(content_type) {
            return Err(Error::InvalidMetadata);
        }
        let mut url = self.object_url(&key)?;
        url.query_pairs_mut().append_pair("uploads", "");
        let response = self.signed_request(Method::POST, url, vec![("content-type", content_type.to_owned())], Vec::new()).await?;
        let body = bounded_body(response).await?;
        let xml = String::from_utf8(body).map_err(|e| Error::Protocol(e.to_string()))?;
        let expected_key = self.owner_prefix.as_ref().map(|prefix| format!("{prefix}/{}", key.as_str())).unwrap_or_else(|| key.as_str());
        let upload_id = validate_initiation_receipt(&xml, &self.config.bucket, &expected_key)?;
        Ok(MultipartUpload { key, upload_id })
    }

    pub fn presign_part(&self, key: &ObjectKey, upload_id: &str, part_number: u16, expires_seconds: u64) -> Result<String, Error> {
        if !(1..=10_000).contains(&part_number) || !valid_upload_id(upload_id) {
            return Err(Error::InvalidMultipart);
        }
        self.presign("PUT", key, vec![("partNumber", part_number.to_string()), ("uploadId", upload_id.to_owned())], expires_seconds)
    }

    pub fn presign_part_sized(&self, key: &ObjectKey, upload_id: &str, part_number: u16, size: u64, expires_seconds: u64) -> Result<String, Error> {
        if !(1..=10_000).contains(&part_number) || !valid_upload_id(upload_id) {
            return Err(Error::InvalidMultipart);
        }
        if size == 0 || size > MAX_S3_PART_BYTES {
            return Err(Error::TooLarge);
        }
        self.presign_with_headers(
            "PUT",
            key,
            vec![("partNumber", part_number.to_string()), ("uploadId", upload_id.to_owned())],
            vec![("content-length", size.to_string())],
            expires_seconds,
        )
    }

    pub fn presign_get(&self, key: &ObjectKey, expires_seconds: u64) -> Result<String, Error> {
        self.presign("GET", key, vec![("response-content-disposition", "attachment".to_owned())], expires_seconds)
    }

    pub fn presign_put(&self, key: &ObjectKey, content_type: &str, expires_seconds: u64) -> Result<String, Error> {
        if !valid_content_type(content_type) {
            return Err(Error::InvalidMetadata);
        }
        self.presign_with_headers("PUT", key, Vec::new(), vec![("content-type", content_type.to_owned())], expires_seconds)
    }

    /// Presigns a PUT with both content type and length bound into SigV4.
    pub fn presign_put_sized(&self, key: &ObjectKey, content_type: &str, size: u64, expires_seconds: u64) -> Result<String, Error> {
        if !valid_content_type(content_type) {
            return Err(Error::InvalidMetadata);
        }
        if size > MAX_S3_OBJECT_BYTES {
            return Err(Error::TooLarge);
        }
        self.presign_with_headers(
            "PUT",
            key,
            Vec::new(),
            vec![("content-length", size.to_string()), ("content-type", content_type.to_owned())],
            expires_seconds,
        )
    }

    pub fn presign_head(&self, key: &ObjectKey, expires_seconds: u64) -> Result<String, Error> {
        self.presign("HEAD", key, Vec::new(), expires_seconds)
    }

    pub fn presign_delete(&self, key: &ObjectKey, expires_seconds: u64) -> Result<String, Error> {
        self.presign("DELETE", key, Vec::new(), expires_seconds)
    }

    pub async fn complete_multipart(&self, upload: &MultipartUpload, parts: &[CompletedPart]) -> Result<(), Error> {
        validate_parts(&upload.upload_id, parts)?;
        let mut url = self.object_url(&upload.key)?;
        url.query_pairs_mut().append_pair("uploadId", &upload.upload_id);
        let body = complete_xml(parts);
        let response = self.signed_request(Method::POST, url, vec![("content-type", "application/xml".to_owned())], body.into_bytes()).await?;
        let body = bounded_body(response).await?;
        let xml = String::from_utf8(body).map_err(|e| Error::Protocol(e.to_string()))?;
        let expected_key =
            self.owner_prefix.as_ref().map(|prefix| format!("{prefix}/{}", upload.key.as_str())).unwrap_or_else(|| upload.key.as_str());
        validate_completion_receipt(&xml, &self.config.bucket, &expected_key)
    }

    /// Aborts a multipart upload. A store that no longer knows the upload (already completed, aborted or expired)
    /// answers 404, reported as `NotFound` so a cleanup can tell "nothing left to free" from a real failure.
    pub async fn abort_multipart(&self, upload: &MultipartUpload) -> Result<(), Error> {
        if !valid_upload_id(&upload.upload_id) {
            return Err(Error::InvalidMultipart);
        }
        let mut url = self.object_url(&upload.key)?;
        url.query_pairs_mut().append_pair("uploadId", &upload.upload_id);
        let response = self.signed_request_any_status(Method::DELETE, url, Vec::new(), Vec::new()).await?;
        validate_abort_status(response.status())
    }

    /// Deletes one object of this (owner-scoped) view. S3 answers 204 for an absent key (MinIO does), so `true` means "no longer
    /// there", not "was there"; `false` is only for a store that answers 404. A repeated erase is therefore not an error. Any other
    /// status is reported and nothing is assumed deleted. Callers that need a count list the keys first.
    pub async fn delete_object(&self, key: &ObjectKey) -> Result<bool, Error> {
        let url = self.object_url(key)?;
        let response = self.signed_request_any_status(Method::DELETE, url, Vec::new(), Vec::new()).await?;
        match response.status() {
            reqwest::StatusCode::OK | reqwest::StatusCode::NO_CONTENT => Ok(true),
            reqwest::StatusCode::NOT_FOUND => Ok(false),
            status => Err(status_error(status)),
        }
    }

    /// Size of a stored object, or `None` when the store has no such object. Used to reconcile what a presigned
    /// transfer did, because the server never sees those bytes.
    pub async fn head_object(&self, key: &ObjectKey) -> Result<Option<u64>, Error> {
        let url = self.object_url(key)?;
        let response = self.signed_request_any_status(Method::HEAD, url, Vec::new(), Vec::new()).await?;
        observed_head_size(response.status(), response.headers())
    }

    /// One page of `ListObjectsV2` under this owner's prefix. A billed request: callers bound how many pages they ask for
    /// and persist `ListPage::next_token` to resume later instead of listing everything at once. Only an owner-scoped
    /// view may list, so a scan can never see another owner's keys.
    pub async fn list_objects_v2(&self, max_keys: u16, continuation_token: Option<&str>) -> Result<ListPage, Error> {
        let prefix = self.owner_prefix.as_deref().ok_or(Error::InvalidConfig)?;
        if !(1..=MAX_LIST_KEYS).contains(&max_keys) || continuation_token.is_some_and(|token| !valid_continuation_token(token)) {
            return Err(Error::InvalidConfig);
        }
        let mut url = self.endpoint.clone();
        let base = url.path().trim_end_matches('/');
        url.set_path(&format!("{base}/{}", aws_encode(&self.config.bucket)));
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("list-type", "2").append_pair("max-keys", &max_keys.to_string()).append_pair("prefix", &format!("{prefix}/"));
            if let Some(token) = continuation_token {
                query.append_pair("continuation-token", token);
            }
        }
        let response = self.signed_request(Method::GET, url, Vec::new(), Vec::new()).await?;
        let body = bounded_body(response).await?;
        let xml = String::from_utf8(body).map_err(|e| Error::Protocol(e.to_string()))?;
        let page = parse_list_page(&xml, prefix, max_keys)?;
        if page.next_token.is_some() && page.next_token.as_deref() == continuation_token {
            return Err(Error::Protocol("object listing did not advance".into()));
        }
        Ok(page)
    }

    /// One page of `ListMultipartUploads`: the unfinished uploads a provider still bills for, used by the operator probe to
    /// prove an abort or a lifecycle rule left nothing behind. Only an owner-scoped view may list. With `server_side_prefix`
    /// the provider filters by this owner's prefix (AWS and GCS do). MinIO answers an empty list for a prefix filter, so the
    /// probe falls back to an unfiltered page and keeps only this owner's keys; `MultipartPage::foreign` counts the rest.
    pub async fn list_multipart_uploads(&self, max_uploads: u16, server_side_prefix: bool) -> Result<MultipartPage, Error> {
        let prefix = self.owner_prefix.as_deref().ok_or(Error::InvalidConfig)?;
        if !(1..=MAX_LIST_KEYS).contains(&max_uploads) {
            return Err(Error::InvalidConfig);
        }
        let mut url = self.endpoint.clone();
        let base = url.path().trim_end_matches('/');
        url.set_path(&format!("{base}/{}", aws_encode(&self.config.bucket)));
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("uploads", "").append_pair("max-uploads", &max_uploads.to_string());
            if server_side_prefix {
                query.append_pair("prefix", &format!("{prefix}/"));
            }
        }
        let response = self.signed_request(Method::GET, url, Vec::new(), Vec::new()).await?;
        let body = bounded_body(response).await?;
        let xml = String::from_utf8(body).map_err(|e| Error::Protocol(e.to_string()))?;
        parse_multipart_page(&xml, prefix, max_uploads, server_side_prefix)
    }

    /// Owner ceilings the server applies to presigned uploads: total bytes and object count.
    pub fn owner_quota(&self) -> (u64, usize) {
        (self.config.max_owner_bytes, self.config.max_objects)
    }

    fn presign(&self, method: &str, key: &ObjectKey, params: Vec<(&str, String)>, expires_seconds: u64) -> Result<String, Error> {
        self.presign_with_headers(method, key, params, Vec::new(), expires_seconds)
    }

    fn presign_with_headers(
        &self,
        method: &str,
        key: &ObjectKey,
        mut params: Vec<(&str, String)>,
        headers: Vec<(&str, String)>,
        expires_seconds: u64,
    ) -> Result<String, Error> {
        if !(1..=MAX_PRESIGN_SECONDS).contains(&expires_seconds) {
            return Err(Error::InvalidConfig);
        }
        let url = self.object_url(key)?;
        let host = url.host_str().ok_or(Error::InvalidConfig)?;
        let host = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        let mut signed_headers = vec![("host".to_owned(), host)];
        signed_headers.extend(headers.into_iter().map(|(name, value)| (name.to_owned(), collapse_spaces(&value))));
        signed_headers.sort_by(|a, b| a.0.cmp(&b.0));
        let canonical_headers = signed_headers.iter().map(|(name, value)| format!("{name}:{value}\n")).collect::<String>();
        let signed_headers_list = signed_headers.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(";");
        let (date, short_date) = aws_time(SystemTime::now())?;
        let scope = format!("{short_date}/{}/s3/aws4_request", self.config.region);
        params.extend([
            ("X-Amz-Algorithm", "AWS4-HMAC-SHA256".to_owned()),
            ("X-Amz-Credential", format!("{}/{}", self.config.access_key, scope)),
            ("X-Amz-Date", date.clone()),
            ("X-Amz-Expires", expires_seconds.to_string()),
            ("X-Amz-SignedHeaders", signed_headers_list.clone()),
        ]);
        if let Some(token) = &self.config.session_token {
            params.push(("X-Amz-Security-Token", token.clone()));
        }
        let mut encoded: Vec<(String, String)> = params.into_iter().map(|(k, v)| (aws_encode(k), aws_encode(&v))).collect();
        encoded.sort();
        let canonical_query = encoded.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
        let canonical = format!("{method}\n{}\n{canonical_query}\n{canonical_headers}\n{signed_headers_list}\nUNSIGNED-PAYLOAD", url.path());
        let to_sign = format!("AWS4-HMAC-SHA256\n{date}\n{scope}\n{}", hex(&Sha256::digest(canonical.as_bytes())));
        let signature = hex(&hmac(&signing_key(&self.config.secret_key, &short_date, &self.config.region), to_sign.as_bytes()));
        let mut final_url = url;
        final_url.set_query(Some(&format!("{canonical_query}&X-Amz-Signature={signature}")));
        Ok(final_url.to_string())
    }

    async fn signed_request(&self, method: Method, url: Url, extra_headers: Vec<(&str, String)>, body: Vec<u8>) -> Result<reqwest::Response, Error> {
        let response = self.signed_request_any_status(method, url, extra_headers, body).await?;
        if !response.status().is_success() {
            return Err(status_error(response.status()));
        }
        Ok(response)
    }

    /// Like `signed_request` but hands every HTTP status back, for callers that treat 404 as an answer.
    async fn signed_request_any_status(
        &self,
        method: Method,
        url: Url,
        extra_headers: Vec<(&str, String)>,
        body: Vec<u8>,
    ) -> Result<reqwest::Response, Error> {
        let (date, short_date) = aws_time(SystemTime::now())?;
        let payload_hash = hex(&Sha256::digest(&body));
        let host = format!("{}{}", url.host_str().ok_or(Error::InvalidConfig)?, url.port().map(|v| format!(":{v}")).unwrap_or_default());
        let mut headers =
            vec![("host".to_owned(), host), ("x-amz-content-sha256".to_owned(), payload_hash.clone()), ("x-amz-date".to_owned(), date.clone())];
        if let Some(token) = &self.config.session_token {
            headers.push(("x-amz-security-token".into(), token.clone()));
        }
        for (name, value) in &extra_headers {
            headers.push((name.to_string(), value.trim().to_owned()));
        }
        headers.sort_by(|a, b| a.0.cmp(&b.0));
        let canonical_headers = headers.iter().map(|(k, v)| format!("{k}:{}\n", collapse_spaces(v))).collect::<String>();
        let signed_headers = headers.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");
        let canonical_query = canonical_query(&url);
        let canonical =
            format!("{}\n{}\n{}\n{}\n{}\n{}", method.as_str(), url.path(), canonical_query, canonical_headers, signed_headers, payload_hash);
        let scope = format!("{short_date}/{}/s3/aws4_request", self.config.region);
        let to_sign = format!("AWS4-HMAC-SHA256\n{date}\n{scope}\n{}", hex(&Sha256::digest(canonical.as_bytes())));
        let signature = hex(&hmac(&signing_key(&self.config.secret_key, &short_date, &self.config.region), to_sign.as_bytes()));
        let authorization =
            format!("AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}", self.config.access_key);
        // The trace header is not one of the signed headers, so adding it does not change the signature.
        let mut request = crate::trace_context::propagate(self.client.request(method, url)).body(body).header("authorization", authorization);
        for (name, value) in headers {
            if name != "host" {
                request = request.header(name, value);
            }
        }
        request.send().await.map_err(|_| Error::Http("object-store transport failed".into()))
    }

    fn object_url(&self, key: &ObjectKey) -> Result<Url, Error> {
        let mut url = self.endpoint.clone();
        let base = url.path().trim_end_matches('/');
        let owner = self.owner_prefix.as_ref().map(|prefix| format!("{prefix}/")).unwrap_or_default();
        url.set_path(&format!("{base}/{}/{owner}{}", aws_encode(&self.config.bucket), key.as_str()));
        Ok(url)
    }
}

/// Upper bound of `max-keys` for one `ListObjectsV2` request (the store's own page maximum).
pub const MAX_LIST_KEYS: u16 = 1000;
const MAX_CONTINUATION_TOKEN_BYTES: usize = 2048;

/// Unfinished multipart uploads under an owner's prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultipartPage {
    pub uploads: Vec<MultipartUpload>,
    /// Uploads under this owner's prefix whose key is not a canonical object id; counted, never adopted.
    pub skipped: usize,
    /// Uploads of other prefixes seen in an unfiltered page; counted only.
    pub foreign: usize,
    pub truncated: bool,
}

/// What one `ListObjectsV2` page held under an owner's prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListPage {
    /// Objects whose key is `<owner_prefix>/<uuid>`, with the size the store reported.
    pub items: Vec<(ObjectKey, u64)>,
    /// Keys under the prefix whose last segment is not a canonical object id. They are counted, never adopted or deleted.
    pub skipped_keys: usize,
    /// Present when the listing is truncated; pass it back to continue after this page.
    pub next_token: Option<String>,
}

/// The SHA-256 namespace an owner's objects live under in the bucket (`<bucket>/<owner_prefix>/<object_id>`).
/// One way: the owner cannot be recovered from it, which is why the ledger keeps an explicit owner table.
pub fn owner_prefix(owner: &str) -> Result<String, Error> {
    if owner.is_empty() || owner.len() > 2048 || owner.chars().any(char::is_control) {
        return Err(Error::InvalidConfig);
    }
    Ok(hex(&Sha256::digest(owner.as_bytes())))
}

/// Splits a bucket-relative key (`<owner_prefix>/<object_id>`, an optional leading `/` is ignored) into its parts.
/// The prefix is only checked for shape; resolving it to an owner is the ledger's job.
pub fn parse_scoped_object_path(path: &str) -> Result<(String, ObjectKey), Error> {
    let (prefix, id) = path.strip_prefix('/').unwrap_or(path).split_once('/').ok_or(Error::InvalidKey)?;
    if !valid_owner_prefix(prefix) {
        return Err(Error::InvalidKey);
    }
    Ok((prefix.to_owned(), ObjectKey::parse(id)?))
}

fn valid_owner_prefix(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_continuation_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= MAX_CONTINUATION_TOKEN_BYTES && !token.chars().any(char::is_control)
}

fn parse_list_page(xml: &str, owner_prefix: &str, max_keys: u16) -> Result<ListPage, Error> {
    let invalid = || Error::Protocol("invalid object listing receipt".into());
    let root = receipt_root(xml, "ListBucketResult").ok_or_else(invalid)?;
    let fields = receipt_children(root).ok_or_else(invalid)?;
    let scope = format!("{owner_prefix}/");
    let mut items = Vec::new();
    let mut skipped_keys = 0;
    let mut seen = 0usize;
    let mut seen_keys = std::collections::HashSet::new();
    for &(tag, entry) in &fields {
        if tag != "Contents" {
            continue;
        }
        seen += 1;
        if seen > usize::from(max_keys) {
            return Err(invalid());
        }
        let entry = receipt_children(entry).ok_or_else(invalid)?;
        let key = receipt_text(&entry, "Key").ok_or_else(invalid)?;
        // Listing also covers completed multipart objects, which can exceed
        // the single-PUT limit. Keep the existing u64 size contract.
        let size = receipt_text(&entry, "Size").and_then(|value| value.parse::<u64>().ok()).ok_or_else(invalid)?;
        let Some(suffix) = key.strip_prefix(&scope) else {
            return Err(invalid());
        };
        if !seen_keys.insert(key.clone()) {
            return Err(invalid());
        }
        // The bucket is case-sensitive even though ObjectKey::parse folds case.
        match ObjectKey::parse(suffix) {
            Ok(object) if object.as_str() == suffix => items.push((object, size)),
            _ => skipped_keys += 1,
        }
    }
    if fields.iter().any(|(tag, _)| *tag == "KeyCount")
        && receipt_text(&fields, "KeyCount").and_then(|value| value.parse::<usize>().ok()) != Some(seen)
    {
        return Err(invalid());
    }
    let next_token = match receipt_text(&fields, "IsTruncated").as_deref() {
        Some("true") => Some(receipt_text(&fields, "NextContinuationToken").filter(|token| valid_continuation_token(token)).ok_or_else(invalid)?),
        Some("false") if !fields.iter().any(|(tag, _)| *tag == "NextContinuationToken") => None,
        _ => return Err(invalid()),
    };
    Ok(ListPage { items, skipped_keys, next_token })
}

fn parse_multipart_page(xml: &str, owner_prefix: &str, max_uploads: u16, filtered: bool) -> Result<MultipartPage, Error> {
    let invalid = || Error::Protocol("invalid multipart listing receipt".into());
    let root = receipt_root(xml, "ListMultipartUploadsResult").ok_or_else(invalid)?;
    let fields = receipt_children(root).ok_or_else(invalid)?;
    let scope = format!("{owner_prefix}/");
    let mut uploads = Vec::new();
    let mut skipped = 0;
    let mut foreign = 0;
    let mut seen = 0usize;
    for &(tag, entry) in &fields {
        if tag != "Upload" {
            continue;
        }
        seen += 1;
        if seen > usize::from(max_uploads) {
            return Err(invalid());
        }
        let entry = receipt_children(entry).ok_or_else(invalid)?;
        let key = receipt_text(&entry, "Key").ok_or_else(invalid)?;
        let upload_id = receipt_text(&entry, "UploadId").filter(|id| valid_upload_id(id)).ok_or_else(invalid)?;
        let Some(suffix) = key.strip_prefix(&scope) else {
            if filtered {
                return Err(invalid());
            }
            foreign += 1;
            continue;
        };
        match ObjectKey::parse(suffix) {
            Ok(object) if object.as_str() == suffix => uploads.push(MultipartUpload { key: object, upload_id }),
            _ => skipped += 1,
        }
    }
    let truncated = match receipt_text(&fields, "IsTruncated").as_deref() {
        Some("true") => true,
        Some("false") => false,
        _ => return Err(invalid()),
    };
    Ok(MultipartPage { uploads, skipped, foreign, truncated })
}

fn validate_certificate_pem_bundle(bundle: &[u8]) -> Result<(), Error> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let text = std::str::from_utf8(bundle).map_err(|_| Error::InvalidConfig)?;
    let mut rest = text.trim();
    let mut count = 0;
    while !rest.is_empty() {
        let Some(after_begin) = rest.strip_prefix(BEGIN) else {
            return Err(Error::InvalidConfig);
        };
        let (body, after_end) = after_begin.split_once(END).ok_or(Error::InvalidConfig)?;
        let encoded: Vec<u8> = body.bytes().filter(|byte| !byte.is_ascii_whitespace()).collect();
        let der = decode_base64(&encoded).ok_or(Error::InvalidConfig)?;
        if !der_is_sequence(&der) {
            return Err(Error::InvalidConfig);
        }
        count += 1;
        rest = after_end.trim();
    }
    if count == 0 {
        return Err(Error::InvalidConfig);
    }
    Ok(())
}

fn decode_base64(encoded: &[u8]) -> Option<Vec<u8>> {
    if encoded.is_empty() || !encoded.len().is_multiple_of(4) {
        return None;
    }
    let mut decoded = Vec::with_capacity(encoded.len() / 4 * 3);
    let (quartets, remainder) = encoded.as_chunks::<4>();
    if !remainder.is_empty() {
        return None;
    }
    for (index, quartet) in quartets.iter().enumerate() {
        let last = index + 1 == encoded.len() / 4;
        let a = base64_digit(quartet[0])? as u32;
        let b = base64_digit(quartet[1])? as u32;
        let c = if quartet[2] == b'=' { 0 } else { base64_digit(quartet[2])? as u32 };
        let d = if quartet[3] == b'=' { 0 } else { base64_digit(quartet[3])? as u32 };
        if (!last && (quartet[2] == b'=' || quartet[3] == b'=')) || (quartet[2] == b'=' && quartet[3] != b'=') {
            return None;
        }
        let value = (a << 18) | (b << 12) | (c << 6) | d;
        decoded.push((value >> 16) as u8);
        if quartet[2] != b'=' {
            decoded.push((value >> 8) as u8);
        }
        if quartet[3] != b'=' {
            decoded.push(value as u8);
        }
    }
    Some(decoded)
}

fn base64_digit(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn der_is_sequence(der: &[u8]) -> bool {
    if der.len() < 2 || der[0] != 0x30 {
        return false;
    }
    let first_length = der[1];
    let (header, content_length) = if first_length & 0x80 == 0 {
        (2, usize::from(first_length))
    } else {
        let octets = usize::from(first_length & 0x7f);
        if octets == 0 || octets > std::mem::size_of::<usize>() || der.len() < 2 + octets || der[2] == 0 {
            return false;
        }
        let mut length = 0usize;
        for byte in &der[2..2 + octets] {
            let Some(next) = length.checked_mul(256).and_then(|n| n.checked_add(usize::from(*byte))) else {
                return false;
            };
            length = next;
        }
        (2 + octets, length)
    };
    header.checked_add(content_length) == Some(der.len())
}

async fn bounded_body(response: reqwest::Response) -> Result<Vec<u8>, Error> {
    if response.content_length().is_some_and(|n| n > MAX_RESPONSE_BYTES as u64) {
        return Err(Error::Protocol("object-store response exceeded limit".into()));
    }
    let mut response = response;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Http("object-store response transport failed".into()))? {
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(Error::Protocol("object-store response exceeded limit".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn read_metadata_file(file: File) -> Result<ObjectMetadata, Error> {
    if file.metadata()?.len() > 4096 {
        return Err(Error::Protocol("object metadata exceeded limit".into()));
    }
    let mut bytes = Vec::with_capacity(4096);
    file.take(4097).read_to_end(&mut bytes)?;
    if bytes.len() > 4096 {
        return Err(Error::Protocol("object metadata exceeded limit".into()));
    }
    let metadata: ObjectMetadata = serde_json::from_slice(&bytes).map_err(|e| Error::Protocol(e.to_string()))?;
    if !valid_content_type(&metadata.content_type) || metadata.etag.len() != 64 || !metadata.etag.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Protocol("invalid object metadata".into()));
    }
    Ok(metadata)
}
fn open_directory(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    options.open(path)
}
fn open_directory_at(parent: &File, name: &str) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::fd::{AsRawFd, FromRawFd};
        let name = CString::new(name).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid path component"))?;
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    #[cfg(not(unix))]
    {
        let _ = (parent, name);
        Err(io::Error::new(io::ErrorKind::Unsupported, "descriptor-relative object access requires Unix"))
    }
}
fn create_directory_at(parent: &File, name: &str) -> Result<(), Error> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::fd::AsRawFd;
        let name = CString::new(name).map_err(|_| Error::UnsafeObjectPath)?;
        let result = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error.into());
            }
        }
        let directory = open_directory_at(parent, name.to_str().map_err(|_| Error::UnsafeObjectPath)?)?;
        set_private_dir_handle(&directory)
    }
    #[cfg(not(unix))]
    {
        let _ = (parent, name);
        Err(Error::UnsafeObjectPath)
    }
}
fn open_regular_at(parent: &File, name: &str) -> Result<File, Error> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::fd::{AsRawFd, FromRawFd};
        let name = CString::new(name).map_err(|_| Error::UnsafeObjectPath)?;
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if fd < 0 {
            let error = io::Error::last_os_error();
            return Err(if error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ELOOP) {
                Error::UnsafeObjectPath
            } else {
                error.into()
            });
        }
        let file = unsafe { File::from_raw_fd(fd) };
        if !file.metadata()?.is_file() {
            return Err(Error::UnsafeObjectPath);
        }
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        let _ = (parent, name);
        Err(Error::UnsafeObjectPath)
    }
}
fn ensure_quota_lock(root: &File) -> Result<(), Error> {
    let lock = open_quota_lock(root)?;
    set_private_file_handle(&lock)
}
/// Only begin_upload's exact generated staging namespace may be reclaimed
/// or erased. A prefix-shaped directory is not proof of an interrupted upload.
fn generated_stage_name(name: &str) -> Result<bool, Error> {
    let Some(suffix) = name.strip_prefix(".stage-") else { return Ok(false) };
    let id = Uuid::parse_str(suffix).map_err(|_| Error::UnsafeObjectPath)?;
    if id.to_string() != suffix || id.get_version_num() != 4 || id.get_variant() != uuid::Variant::RFC4122 {
        return Err(Error::UnsafeObjectPath);
    }
    Ok(true)
}

fn acquire_quota_lock(root: &File) -> Result<File, Error> {
    use std::os::fd::AsRawFd;
    let lock = open_quota_lock(root)?;
    let result = unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::WouldBlock { Err(Error::Capacity) } else { Err(error.into()) };
    }
    Ok(lock)
}
fn open_quota_lock(root: &File) -> Result<File, Error> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::fd::{AsRawFd, FromRawFd};
        let name = CString::new(".quota-lock").expect("static path segment");
        let fd = unsafe { libc::openat(root.as_raw_fd(), name.as_ptr(), libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600) };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let file = unsafe { File::from_raw_fd(fd) };
        if !file.metadata()?.is_file() {
            return Err(Error::UnsafeObjectPath);
        }
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        let _ = root;
        Err(Error::UnsafeObjectPath)
    }
}
fn set_private_file_handle(file: &File) -> Result<(), Error> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if unsafe { libc::fchmod(file.as_raw_fd(), 0o600) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
    }
    Ok(())
}
fn directory_names(directory: &File, max_entries: usize) -> Result<Vec<String>, Error> {
    #[cfg(unix)]
    {
        use std::ffi::CStr;
        use std::os::fd::AsRawFd;
        let current = std::ffi::CString::new(".").expect("static path segment");
        let duplicate = unsafe { libc::openat(directory.as_raw_fd(), current.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
        if duplicate < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let stream = unsafe { libc::fdopendir(duplicate) };
        if stream.is_null() {
            unsafe { libc::close(duplicate) };
            return Err(io::Error::last_os_error().into());
        }
        let mut entries = Vec::new();
        loop {
            clear_errno();
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() {
                let error = io::Error::last_os_error();
                if error.raw_os_error().is_some_and(|errno| errno != 0) {
                    unsafe { libc::closedir(stream) };
                    return Err(error.into());
                }
                break;
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            let name = name.to_string_lossy();
            if name == "." || name == ".." {
                continue;
            }
            if entries.len() >= max_entries {
                unsafe { libc::closedir(stream) };
                return Err(Error::QuotaExceeded);
            }
            entries.push(name.into_owned());
        }
        unsafe { libc::closedir(stream) };
        Ok(entries)
    }
    #[cfg(not(unix))]
    {
        let _ = (directory, max_entries);
        Err(Error::UnsafeObjectPath)
    }
}
#[cfg(target_os = "macos")]
fn clear_errno() {
    unsafe { *libc::__error() = 0 };
}
#[cfg(any(target_os = "linux", target_os = "android"))]
fn clear_errno() {
    unsafe { *libc::__errno_location() = 0 };
}
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android")))]
fn clear_errno() {}
fn create_private_file_at(parent: &File, name: &str) -> Result<File, Error> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::fd::{AsRawFd, FromRawFd};
        let name = CString::new(name).map_err(|_| Error::UnsafeObjectPath)?;
        let fd = unsafe {
            libc::openat(parent.as_raw_fd(), name.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600)
        };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    #[cfg(not(unix))]
    {
        let _ = (parent, name);
        Err(Error::UnsafeObjectPath)
    }
}
fn unlink_file_at(parent: &File, directory: &str, name: &str) -> Result<(), Error> {
    let directory = open_directory_at(parent, directory)?;
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::fd::AsRawFd;
        let name = CString::new(name).map_err(|_| Error::UnsafeObjectPath)?;
        let result = unsafe { libc::unlinkat(directory.as_raw_fd(), name.as_ptr(), 0) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::NotFound {
                return Err(error.into());
            }
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (directory, name);
        Err(Error::UnsafeObjectPath)
    }
}
fn unlink_directory_at(parent: &File, name: &str) -> Result<(), Error> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::fd::AsRawFd;
        let directory = match open_directory_at(parent, name) {
            Ok(directory) => directory,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        for entry in ["data", "metadata.json"] {
            let entry = CString::new(entry).expect("static path segment");
            if unsafe { libc::unlinkat(directory.as_raw_fd(), entry.as_ptr(), 0) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::NotFound {
                    return Err(error.into());
                }
            }
        }
        drop(directory);
        let name = CString::new(name).map_err(|_| Error::UnsafeObjectPath)?;
        let result = unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error.into()) }
    }
    #[cfg(not(unix))]
    {
        let _ = (parent, name);
        Err(Error::UnsafeObjectPath)
    }
}
fn rename_at(parent: &File, source: &str, destination: &str) -> Result<(), Error> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::fd::AsRawFd;
        let source = CString::new(source).map_err(|_| Error::UnsafeObjectPath)?;
        let destination = CString::new(destination).map_err(|_| Error::UnsafeObjectPath)?;
        if unsafe { libc::renameat(parent.as_raw_fd(), source.as_ptr(), parent.as_raw_fd(), destination.as_ptr()) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (parent, source, destination);
        Err(Error::UnsafeObjectPath)
    }
}
fn set_private_dir_handle(directory: &File) -> Result<(), Error> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if unsafe { libc::fchmod(directory.as_raw_fd(), 0o700) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
    }
    Ok(())
}
fn valid_content_type(value: &str) -> bool {
    crate::files::valid_media_type(value)
}
fn valid_bucket(value: &str) -> bool {
    !value.is_empty() && value.len() <= 255 && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
}
fn valid_segment(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn valid_upload_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 2048 && !value.chars().any(char::is_control)
}
fn validate_parts(upload_id: &str, parts: &[CompletedPart]) -> Result<(), Error> {
    if !valid_upload_id(upload_id) || parts.is_empty() || parts.len() > 10_000 {
        return Err(Error::InvalidMultipart);
    }
    let mut previous = 0;
    for part in parts {
        if part.number == 0
            || part.number > 10_000
            || part.number <= previous
            || part.etag.is_empty()
            || part.etag.len() > 256
            || part.etag.chars().any(char::is_control)
        {
            return Err(Error::InvalidMultipart);
        }
        previous = part.number;
    }
    Ok(())
}
/// A positive completion receipt is required even when the HTTP status is
/// 200. S3-compatible providers may return an embedded error after headers.
/// Accept the existing unprefixed XML response contract, not arbitrary XML.
// A 202 only acknowledges acceptance, not completion. Preserve compatible
// synchronous 200/204 responses and the existing ambiguous 404 path.
fn status_error(status: reqwest::StatusCode) -> Error {
    match status {
        reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN => Error::AccessDenied,
        _ => Error::Http(format!("object store returned {status}")),
    }
}
fn validate_abort_status(status: reqwest::StatusCode) -> Result<(), Error> {
    match status {
        reqwest::StatusCode::OK | reqwest::StatusCode::NO_CONTENT => Ok(()),
        reqwest::StatusCode::NOT_FOUND => Err(Error::NotFound),
        _ => Err(status_error(status)),
    }
}

// Quota settlement needs a full-object observation, not a partial response
// or a successful status with absent/ambiguous length metadata.
fn observed_head_size(status: reqwest::StatusCode, headers: &reqwest::header::HeaderMap) -> Result<Option<u64>, Error> {
    match status {
        reqwest::StatusCode::NOT_FOUND => Ok(None),
        reqwest::StatusCode::OK => {
            if headers.contains_key(reqwest::header::CONTENT_RANGE) {
                return Err(Error::Protocol("object store returned a partial HEAD".into()));
            }
            let lengths = headers.get_all(reqwest::header::CONTENT_LENGTH);
            let mut values = lengths.iter();
            let size = values
                .next()
                .and_then(|value| value.to_str().ok())
                .filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
                .and_then(|value| value.parse::<u64>().ok());
            if values.next().is_some() {
                return Err(Error::Protocol("object store returned ambiguous content-length".into()));
            }
            size.map(Some).ok_or_else(|| Error::Protocol("object store omitted or invalid content-length".into()))
        }
        _ => Err(status_error(status)),
    }
}

fn validate_initiation_receipt(xml: &str, bucket: &str, key: &str) -> Result<String, Error> {
    let invalid = || Error::Protocol("invalid multipart initiation receipt".into());
    let root = receipt_root(xml, "InitiateMultipartUploadResult").ok_or_else(invalid)?;
    let fields = receipt_children(root).ok_or_else(invalid)?;
    if receipt_text(&fields, "Bucket").as_deref() != Some(bucket) || receipt_text(&fields, "Key").as_deref() != Some(key) {
        return Err(invalid());
    }
    receipt_text(&fields, "UploadId").filter(|id| valid_upload_id(id)).ok_or_else(invalid)
}

fn validate_completion_receipt(xml: &str, bucket: &str, key: &str) -> Result<(), Error> {
    let invalid = || Error::Protocol("invalid multipart completion receipt".into());
    let root = receipt_root(xml, "CompleteMultipartUploadResult").ok_or_else(invalid)?;
    let fields = receipt_children(root).ok_or_else(invalid)?;
    if receipt_text(&fields, "Bucket").as_deref() != Some(bucket)
        || receipt_text(&fields, "Key").as_deref() != Some(key)
        || !receipt_text(&fields, "ETag").is_some_and(|etag| !etag.trim().is_empty() && etag.len() <= 256 && !etag.chars().any(char::is_control))
    {
        return Err(invalid());
    }
    Ok(())
}

// Deliberately narrow S3 XML envelope: unprefixed elements, optional default
// namespace, no declarations inside the root. Never search descendants for
// receipt identity or pagination fields. This is not a general XML parser.
fn receipt_root<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let mut body = xml.trim();
    if body.starts_with("<?xml ") {
        body = body.split_once("?>")?.1.trim_start();
    }
    let start = body.strip_prefix('<')?.strip_prefix(name)?;
    if !start.starts_with('>') && !start.starts_with(char::is_whitespace) {
        return None;
    }
    let (attributes, inner) = start.split_once('>')?;
    let attributes = attributes.trim();
    if !attributes.is_empty() {
        let namespace = attributes.strip_prefix("xmlns=")?;
        let quote = namespace.chars().next()?;
        if !matches!(quote, '"' | '\'') {
            return None;
        }
        let uri = namespace.strip_prefix(quote)?.strip_suffix(quote)?;
        if uri.is_empty() || uri.contains(quote) || uri.contains('<') {
            return None;
        }
    }
    let closing = format!("</{name}>");
    let inner = inner.strip_suffix(closing.as_str())?;
    if inner.contains("<!") || inner.contains("<?") || inner.contains("<Error") || inner.contains(":Error") {
        return None;
    }
    Some(inner)
}

fn receipt_children(body: &str) -> Option<Vec<(&str, &str)>> {
    receipt_children_at_depth(body, 0)
}

fn receipt_children_at_depth(mut body: &str, depth: usize) -> Option<Vec<(&str, &str)>> {
    if depth > 4 {
        return None;
    }
    let mut fields = Vec::new();
    while !body.trim().is_empty() {
        let (opening, rest) = body.trim_start().strip_prefix('<')?.split_once('>')?;
        let (tag, empty) = match opening.strip_suffix('/') {
            Some(tag) => (tag.trim_end(), true),
            None => (opening, false),
        };
        if tag.is_empty() || !tag.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
            return None;
        }
        if empty {
            fields.push((tag, ""));
            body = rest;
        } else {
            let closing = format!("</{tag}>");
            let (value, remaining) = rest.split_once(closing.as_str())?;
            // Same-name nested elements are outside the supported S3 shape.
            if value.contains(format!("<{tag}>").as_str()) || value.contains(format!("<{tag} ").as_str()) {
                return None;
            }
            if value.contains('<') {
                receipt_children_at_depth(value, depth + 1)?;
            }
            fields.push((tag, value));
            body = remaining;
        }
    }
    Some(fields)
}

fn receipt_text(fields: &[(&str, &str)], name: &str) -> Option<String> {
    let mut matches = fields.iter().filter(|(tag, _)| *tag == name);
    let (_, value) = *matches.next()?;
    if matches.next().is_some() || value.contains('<') {
        return None;
    }
    Some(value.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
}

fn complete_xml(parts: &[CompletedPart]) -> String {
    let mut xml = String::from("<CompleteMultipartUpload>");
    for part in parts {
        xml.push_str(&format!("<Part><PartNumber>{}</PartNumber><ETag>{}</ETag></Part>", part.number, xml_escape(&part.etag)));
    }
    xml.push_str("</CompleteMultipartUpload>");
    xml
}
fn xml_escape(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}
fn canonical_query(url: &Url) -> String {
    let mut pairs: Vec<(String, String)> = url.query_pairs().map(|(k, v)| (aws_encode(&k), aws_encode(&v))).collect();
    pairs.sort();
    pairs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
}
fn aws_encode(value: &str) -> String {
    let mut output = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(byte as char);
        } else {
            output.push_str(&format!("%{byte:02X}"));
        }
    }
    output
}
fn collapse_spaces(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn hmac(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner_key = [0x36u8; 64];
    let mut outer_key = [0x5cu8; 64];
    for i in 0..64 {
        inner_key[i] ^= block[i];
        outer_key[i] ^= block[i];
    }
    let mut inner = Sha256::new();
    inner.update(inner_key);
    inner.update(message);
    let inner = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(outer_key);
    outer.update(inner);
    outer.finalize().into()
}
fn signing_key(secret: &str, date: &str, region: &str) -> [u8; 32] {
    let first = hmac(format!("AWS4{secret}").as_bytes(), date.as_bytes());
    let second = hmac(&first, region.as_bytes());
    let third = hmac(&second, b"s3");
    hmac(&third, b"aws4_request")
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn aws_time(time: SystemTime) -> Result<(String, String), Error> {
    let seconds = time.duration_since(UNIX_EPOCH).map_err(|_| Error::InvalidConfig)?.as_secs();
    let days = (seconds / 86_400) as i64;
    let day_seconds = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = day_seconds / 3600;
    let minute = day_seconds % 3600 / 60;
    let second = day_seconds % 60;
    let short = format!("{year:04}{month:02}{day:02}");
    Ok((format!("{short}T{hour:02}{minute:02}{second:02}Z"), short))
}
fn civil_from_days(days_since_epoch: i64) -> (i64, i64, i64) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod sigv4_tests {
    use super::*;

    #[test]
    fn presigned_get_defaults_to_attachment_without_overriding_object_content_type() {
        let store = S3Store::new(S3Config::new("https://objects.example.test", "bucket", "us-east-1", "ak", "sk")).unwrap();
        let key = ObjectKey::parse("00000000-0000-4000-8000-000000000001").unwrap();
        let url = store.presign_get(&key, 300).unwrap();
        assert!(url.contains("response-content-disposition=attachment"));
        assert!(url.contains("X-Amz-Signature="));
        assert!(!url.contains("response-content-type="));
    }

    #[test]
    fn custom_ca_is_explicit_and_invalid_certificates_are_rejected() {
        for (index, certificate) in
            [b"not a certificate".as_slice(), b"-----BEGIN CERTIFICATE-----\ninvalid\n-----END CERTIFICATE-----".as_slice()].into_iter().enumerate()
        {
            let config = S3Config::new("https://localhost:9000", "bucket", "us-east-1", "ak", "sk").with_root_certificate_pem(certificate);
            assert!(matches!(S3Store::new(config), Err(Error::InvalidConfig)), "invalid certificate #{index} was accepted");
        }
    }

    #[test]
    fn signing_key_matches_the_official_s3_presign_example() {
        let secret = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
        let canonical = "GET\n/test.txt\nX-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKIAIOSFODNN7EXAMPLE%2F20130524%2Fus-east-1%2Fs3%2Faws4_request&X-Amz-Date=20130524T000000Z&X-Amz-Expires=86400&X-Amz-SignedHeaders=host\nhost:examplebucket.s3.amazonaws.com\n\nhost\nUNSIGNED-PAYLOAD";
        let to_sign =
            format!("AWS4-HMAC-SHA256\n20130524T000000Z\n20130524/us-east-1/s3/aws4_request\n{}", hex(&Sha256::digest(canonical.as_bytes())));
        let signature = hex(&hmac(&signing_key(secret, "20130524", "us-east-1"), to_sign.as_bytes()));
        assert_eq!(signature, "aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404");
    }
}

#[cfg(test)]
mod list_tests {
    use super::*;

    const PREFIX: &str = "2bd806c97f0e00af1a1fc3328fa763a9269723c8db8fac4f93af71db186d6e90";
    const ID_A: &str = "00000000-0000-4000-8000-000000000001";
    const ID_B: &str = "00000000-0000-4000-8000-000000000002";
    const ID_C: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

    fn entry(key: &str, size: u64) -> String {
        format!(
            "<Contents><Key>{key}</Key><LastModified>2026-11-06T00:00:00.000Z</LastModified><ETag>&quot;e&quot;</ETag><Size>{size}</Size></Contents>"
        )
    }

    fn page(entries: &[String], truncated: Option<&str>) -> String {
        let tail = match truncated {
            Some(token) => format!("<IsTruncated>true</IsTruncated><NextContinuationToken>{token}</NextContinuationToken>"),
            None => "<IsTruncated>false</IsTruncated>".to_owned(),
        };
        format!(
            "<?xml version=\"1.0\"?><ListBucketResult><Name>b</Name><KeyCount>{}</KeyCount>{}{tail}</ListBucketResult>",
            entries.len(),
            entries.concat()
        )
    }

    #[test]
    fn owner_prefix_is_the_sha256_of_the_owner_and_rejects_unusable_owners() {
        assert_eq!(owner_prefix("alice").unwrap(), PREFIX);
        assert!(owner_prefix("").is_err());
        assert!(owner_prefix("a\nb").is_err());
        assert!(owner_prefix(&"x".repeat(2049)).is_err());
        let store = S3Store::new(S3Config::new("https://objects.example.test", "bucket", "us-east-1", "ak", "sk")).unwrap();
        assert_eq!(store.for_owner("alice").unwrap().owner_prefix.as_deref(), Some(PREFIX));
    }

    #[test]
    fn list_page_xml_yields_objects_sizes_and_the_continuation_token() {
        let xml = page(&[entry(&format!("{PREFIX}/{ID_A}"), 7), entry(&format!("{PREFIX}/{ID_B}"), 0)], Some("tok+/=1"));
        let parsed = parse_list_page(&xml, PREFIX, 250).unwrap();
        assert_eq!(parsed.items, vec![(ObjectKey::parse(ID_A).unwrap(), 7), (ObjectKey::parse(ID_B).unwrap(), 0)]);
        assert_eq!(parsed.skipped_keys, 0);
        assert_eq!(parsed.next_token.as_deref(), Some("tok+/=1"));
        let last = parse_list_page(&page(&[], None), PREFIX, 250).unwrap();
        assert_eq!((last.items.len(), last.next_token), (0, None));
    }

    #[test]
    fn non_uuid_suffixes_are_counted_as_skipped_and_never_returned() {
        let xml = page(
            &[
                entry(&format!("{PREFIX}/{ID_A}"), 1),
                entry(&format!("{PREFIX}/readme.txt"), 2),
                entry(&format!("{PREFIX}/{}", ID_C.to_uppercase()), 3),
                entry(&format!("{PREFIX}/nested/{ID_B}"), 4),
                entry(&format!("{PREFIX}/"), 0),
            ],
            None,
        );
        let parsed = parse_list_page(&xml, PREFIX, 250).unwrap();
        assert_eq!(parsed.items, vec![(ObjectKey::parse(ID_A).unwrap(), 1)]);
        assert_eq!(parsed.skipped_keys, 4);
    }

    #[test]
    fn a_key_outside_the_owner_prefix_is_a_protocol_error() {
        let other = "f".repeat(64);
        for key in [format!("{other}/{ID_A}"), ID_A.to_owned(), format!("{PREFIX}{ID_A}")] {
            let xml = page(&[entry(&format!("{PREFIX}/{ID_B}"), 1), entry(&key, 1)], None);
            assert!(matches!(parse_list_page(&xml, PREFIX, 250), Err(Error::Protocol(_))), "{key} must not be accepted");
        }
    }

    #[test]
    fn malformed_listings_are_protocol_errors() {
        let good = entry(&format!("{PREFIX}/{ID_A}"), 1);
        for xml in [
            "<Error><Code>AccessDenied</Code></Error>".to_owned(),
            "<html></html>".to_owned(),
            page(&[entry(&format!("{PREFIX}/{ID_A}"), 1).replace("<Size>1</Size>", "<Size>x</Size>")], None),
            page(&[entry(&format!("{PREFIX}/{ID_A}"), 1).replace("<Size>1</Size>", "")], None),
            // Truncated but no token to continue with.
            page(std::slice::from_ref(&good), None).replace("false", "true"),
            // More keys than max-keys asked for.
            page(&[good.clone(), good.clone()], None),
            page(std::slice::from_ref(&good), None).replace("</ListBucketResult>", ""),
            page(std::slice::from_ref(&good), None).replace("<IsTruncated>false</IsTruncated>", ""),
            page(std::slice::from_ref(&good), None).replace("false", "unknown"),
            page(std::slice::from_ref(&good), None).replace("<KeyCount>1</KeyCount>", "<KeyCount>0</KeyCount>"),
            page(std::slice::from_ref(&good), None).replace("<Size>1</Size>", "<Size>1</Size><Size>2</Size>"),
            page(std::slice::from_ref(&good), None)
                .replace("<IsTruncated>false</IsTruncated>", "<Metadata><IsTruncated>false</IsTruncated></Metadata>"),
            page(std::slice::from_ref(&good), None)
                .replace("</ListBucketResult>", "<NextContinuationToken>unexpected</NextContinuationToken></ListBucketResult>"),
        ] {
            assert!(matches!(parse_list_page(&xml, PREFIX, 1), Err(Error::Protocol(_))), "{xml}");
        }
        assert!(parse_list_page(&page(std::slice::from_ref(&good), None), PREFIX, 1).is_ok());
        assert!(parse_list_page(&page(&[good.clone(), good.clone()], None), PREFIX, 2).is_err());
        let multipart_size = MAX_S3_OBJECT_BYTES + 1;
        let large = entry(&format!("{PREFIX}/{ID_A}"), multipart_size);
        let parsed = parse_list_page(&page(&[large], None), PREFIX, 1).unwrap();
        assert_eq!(parsed.items[0].1, multipart_size);
    }

    #[test]
    fn scoped_object_paths_split_into_prefix_and_key() {
        let (prefix, key) = parse_scoped_object_path(&format!("{PREFIX}/{ID_A}")).unwrap();
        assert_eq!((prefix.as_str(), key.as_str()), (PREFIX, ID_A.to_owned()));
        assert_eq!(parse_scoped_object_path(&format!("/{PREFIX}/{ID_A}")).unwrap().1.as_str(), ID_A);
        for bad in [
            ID_A.to_owned(),
            format!("{PREFIX}/"),
            format!("short/{ID_A}"),
            format!("{}/{ID_A}", PREFIX.to_uppercase()),
            format!("{PREFIX}/x/{ID_A}"),
        ] {
            assert!(parse_scoped_object_path(&bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn only_an_owner_scoped_store_with_sane_arguments_may_list() {
        let store = S3Store::new(S3Config::new("https://objects.example.test", "bucket", "us-east-1", "ak", "sk")).unwrap();
        assert!(matches!(store.list_objects_v2(250, None).await, Err(Error::InvalidConfig)), "an unscoped store would list every owner");
        let scoped = store.for_owner("alice").unwrap();
        for (max_keys, token) in [(0, None), (MAX_LIST_KEYS + 1, None), (10, Some("")), (10, Some("a\nb"))] {
            assert!(matches!(scoped.list_objects_v2(max_keys, token).await, Err(Error::InvalidConfig)), "{max_keys} {token:?}");
        }
    }
}

#[cfg(test)]
mod multipart_completion_receipt_tests {
    use super::*;

    #[test]
    fn only_synchronous_abort_acknowledgement_can_release_the_reservation() {
        use reqwest::StatusCode;
        for status in [StatusCode::OK, StatusCode::NO_CONTENT] {
            assert!(validate_abort_status(status).is_ok());
        }
        assert!(matches!(validate_abort_status(StatusCode::NOT_FOUND), Err(Error::NotFound)));
        for status in [StatusCode::ACCEPTED, StatusCode::PARTIAL_CONTENT, StatusCode::INTERNAL_SERVER_ERROR] {
            assert!(matches!(validate_abort_status(status), Err(Error::Http(_))));
        }
        // 403 is still a refusal that releases nothing; it is now reported as a permission failure instead of a generic HTTP error.
        assert!(matches!(validate_abort_status(StatusCode::FORBIDDEN), Err(Error::AccessDenied)));
    }

    #[test]
    fn head_requires_full_object_status_and_unambiguous_decimal_size() {
        use reqwest::StatusCode;
        use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, HeaderMap, HeaderValue};
        let mut headers = HeaderMap::new();
        assert!(observed_head_size(StatusCode::OK, &headers).is_err());
        assert_eq!(observed_head_size(StatusCode::NOT_FOUND, &headers).unwrap(), None);
        for valid in ["0", "123", "18446744073709551615"] {
            headers.insert(CONTENT_LENGTH, HeaderValue::from_str(valid).unwrap());
            assert_eq!(observed_head_size(StatusCode::OK, &headers).unwrap(), Some(valid.parse::<u64>().unwrap()));
        }
        for invalid in ["+1", "-1", "1, 2", "18446744073709551616", ""] {
            headers.insert(CONTENT_LENGTH, HeaderValue::from_str(invalid).unwrap());
            assert!(observed_head_size(StatusCode::OK, &headers).is_err());
        }
        headers.insert(CONTENT_LENGTH, HeaderValue::from_static("10"));
        for status in [StatusCode::ACCEPTED, StatusCode::NO_CONTENT, StatusCode::PARTIAL_CONTENT, StatusCode::FORBIDDEN] {
            assert!(observed_head_size(status, &headers).is_err());
        }
        headers.append(CONTENT_LENGTH, HeaderValue::from_static("20"));
        assert!(observed_head_size(StatusCode::OK, &headers).is_err());
        headers.insert(CONTENT_LENGTH, HeaderValue::from_static("10"));
        headers.insert(CONTENT_RANGE, HeaderValue::from_static("bytes 0-9/100"));
        assert!(observed_head_size(StatusCode::OK, &headers).is_err());
    }

    #[test]
    fn initiation_requires_matching_bucket_key_and_a_unique_upload_id() {
        let valid = r#"<InitiateMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Bucket>b</Bucket><Key>owner/id</Key><UploadId>one&amp;two</UploadId></InitiateMultipartUploadResult>"#;
        assert_eq!(validate_initiation_receipt(valid, "b", "owner/id").unwrap(), "one&two");
        for bad in [
            "<UploadId>one</UploadId>".to_owned(),
            valid.replace("owner/id", "other/id"),
            valid.replace("<Bucket>b</Bucket>", "<Bucket>other</Bucket>"),
            valid.replace("<UploadId>one&amp;two</UploadId>", "<UploadId/>"),
            valid.replace("</UploadId>", "</UploadId><UploadId>duplicate</UploadId>"),
            valid.replace("<UploadId>one&amp;two</UploadId>", "<Other><UploadId>one</UploadId></Other>"),
            valid.replace("</InitiateMultipartUploadResult>", ""),
        ] {
            assert!(validate_initiation_receipt(&bad, "b", "owner/id").is_err(), "{bad}");
        }
    }

    #[test]
    fn successful_http_status_requires_a_matching_completion_receipt() {
        let valid = r#"<?xml version="1.0"?><CompleteMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Bucket>b</Bucket><Key>owner/id</Key><ETag>&quot;abc-2&quot;</ETag></CompleteMultipartUploadResult>"#;
        assert!(validate_completion_receipt(valid, "b", "owner/id").is_ok());
        for bad in [
            "".to_owned(),
            "<Error xmlns=\"urn:s3\"><Code>InternalError</Code></Error>".to_owned(),
            "<CompleteMultipartUploadResult/>".to_owned(),
            valid.replace("owner/id", "other/id"),
            valid.replace("<Bucket>b</Bucket>", "<Bucket>elsewhere</Bucket>"),
            valid.replace("<ETag>&quot;abc-2&quot;</ETag>", ""),
            valid.replace("<Key>owner/id</Key>", "<Key>owner/id</Key><Key>other/id</Key>"),
            valid.replace("</CompleteMultipartUploadResult>", ""),
            valid.replace("<Bucket>b</Bucket>", "<Metadata><Bucket>b</Bucket></Metadata>"),
            valid.replace("<ETag>&quot;abc-2&quot;</ETag>", "<ETag>   </ETag>"),
            valid.replace("<ETag>&quot;abc-2&quot;</ETag>", "<ETag><Value>abc</Value></ETag>"),
            valid.replace("</CompleteMultipartUploadResult>", "<Other><Broken></Other></CompleteMultipartUploadResult>"),
        ] {
            assert!(validate_completion_receipt(&bad, "b", "owner/id").is_err(), "{bad}");
        }
    }
    #[test]
    fn permission_statuses_are_access_denied_and_other_failures_are_not() {
        use reqwest::StatusCode;
        for denied in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
            assert!(matches!(status_error(denied), Error::AccessDenied), "{denied}");
        }
        for other in [StatusCode::BAD_REQUEST, StatusCode::NOT_FOUND, StatusCode::INTERNAL_SERVER_ERROR, StatusCode::SERVICE_UNAVAILABLE] {
            assert!(matches!(status_error(other), Error::Http(_)), "{other}");
        }
        assert!(matches!(validate_abort_status(StatusCode::FORBIDDEN), Err(Error::AccessDenied)));
        assert!(matches!(validate_abort_status(StatusCode::NOT_FOUND), Err(Error::NotFound)));
        assert!(matches!(observed_head_size(StatusCode::FORBIDDEN, &reqwest::header::HeaderMap::new()), Err(Error::AccessDenied)));
    }

    #[test]
    fn multipart_listing_keeps_only_the_owner_scope_and_rejects_foreign_keys_when_the_provider_filtered() {
        let owner = "a".repeat(64);
        let key = "7de0de57-f817-43f6-9de0-715e92310acd";
        let upload = |k: &str, id: &str| {
            format!(
                "<Upload><Key>{k}</Key><UploadId>{id}</UploadId><Initiator><ID></ID></Initiator><Initiated>2026-01-01T00:00:00Z</Initiated></Upload>"
            )
        };
        let page = |body: &str, truncated: &str| {
            format!(
                "<?xml version=\"1.0\"?><ListMultipartUploadsResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Bucket>b</Bucket><IsTruncated>{truncated}</IsTruncated>{body}</ListMultipartUploadsResult>"
            )
        };
        let own = upload(&format!("{owner}/{key}"), "up1");
        let stray = upload(&format!("{owner}/not-an-object-id"), "up2");
        let foreign = upload(&format!("{}/{key}", "b".repeat(64)), "up3");
        let parsed = parse_multipart_page(&page(&format!("{own}{stray}"), "false"), &owner, 10, true).unwrap();
        assert_eq!((parsed.uploads.len(), parsed.skipped, parsed.foreign, parsed.truncated), (1, 1, 0, false));
        assert_eq!(parsed.uploads[0].key.as_str(), key);
        assert_eq!(parsed.uploads[0].upload_id, "up1");
        assert!(parse_multipart_page(&page(&foreign, "false"), &owner, 10, true).is_err(), "a provider that filtered must not return another prefix");
        let unfiltered = parse_multipart_page(&page(&format!("{foreign}{own}"), "true"), &owner, 10, false).unwrap();
        assert_eq!((unfiltered.uploads.len(), unfiltered.foreign, unfiltered.truncated), (1, 1, true));
        assert!(parse_multipart_page(&page(&own, "maybe"), &owner, 10, true).is_err());
        assert!(parse_multipart_page(&page(&format!("{own}{own}"), "false"), &owner, 1, true).is_err(), "more entries than requested");
        assert!(parse_multipart_page("<Error><Code>AccessDenied</Code></Error>", &owner, 10, true).is_err());
    }
}


#[cfg(test)]
mod local_erase_race_tests {
    use super::*;

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn local_erase_excludes_a_stage_to_commit_race_before_listing_and_through_deletion() {
        let scratch = Scratch(std::env::temp_dir().join(format!("aip-local-erase-{}", Uuid::new_v4())));
        let base = LocalStore::new(LocalConfig::new(&scratch.0)).unwrap();
        let owner = "fixture-owner";
        let scoped = base.for_owner(owner).unwrap();
        let mut upload = Some(scoped.begin_upload("text/plain").unwrap());
        upload.as_mut().unwrap().write_chunk(b"committing").unwrap();
        let planned = upload.as_ref().unwrap().key().clone();
        let mut reached = false;
        // If erase enumerated before locking, the active upload could finish
        // at this exact boundary. The stale list would then contain only its
        // vanished stage, not the committed key.
        let refused = base.erase_owner_after_list(owner, || {
            reached = true;
            upload.take().unwrap().finish().unwrap();
        });
        assert!(matches!(refused, Err(Error::Capacity)), "the namespace must be locked before enumeration");
        assert!(!reached, "the stage→commit interleaving never reached enumeration");
        assert!(scoped.stat(&planned).unwrap().is_none(), "the active stage is still unpublished");
        let (key, metadata) = upload.take().unwrap().finish().unwrap();
        assert_eq!(key, planned);
        assert_eq!(scoped.stat(&key).unwrap(), Some(metadata));

        // The retry now lists the committed key. Other same-namespace
        // mutators must still refuse while the list is held for deletion.
        let removed = base
            .erase_owner_after_list(owner, || {
                assert!(matches!(scoped.begin_upload("text/plain"), Err(Error::Capacity)));
                assert!(matches!(scoped.delete(&key), Err(Error::Capacity)));
                assert!(scoped.stat(&key).unwrap().is_some(), "read-only stat does not deadlock on the quota lock");
            })
            .unwrap();
        assert_eq!(removed, 1);
        assert!(scoped.stat(&key).unwrap().is_none());
        assert_eq!(base.erase_owner(owner).unwrap(), 0);
        let entries = directory_names(&scoped.root_dir, usize::MAX).unwrap();
        assert_eq!(entries, vec![".quota-lock".to_owned()]);
    }
}
