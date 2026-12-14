//! The models of the [`Docling`](crate::Docling) converter: where they are, and their download.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use reqwest::{Client, Response};
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncWriteExt as _;

use crate::error::{Error, Result};

/// The environment variable docling.rs reads the models' folder from.
pub const DOCLING_MODELS_ENV: &str = "DOCLING_RS_MODELS_DIR";

/// docling.rs' snapshot of its model release that fits the `docling` version in `Cargo.toml`.
/// A snapshot never changes, and is named after the checksum of its `SHA256SUMS`.
const RELEASE: &str = "https://github.com/docling-project/docling.rs/releases/download/\
                       models-v1-4bf6ab59c6bf";
/// Checksum of the snapshot's `SHA256SUMS`, which has the checksums of all files.
const SUMS_SHA256: &str = "4bf6ab59c6bf29c4ec75e7b2c98069c2befdfec085a26fa2e3c7b5ea5e5003bd";

/// Files of the release and their place in the models' folder: of each model only the variant
/// docling.rs picks on a CPU, about 480 MB, and the licenses.
const FILES: [(&str, &str); 17] = [
    ("layout_heron_int8.onnx", "layout_heron_int8.onnx"),
    // For pages the smaller one is unsure about.
    ("layout_heron.onnx", "layout_heron.onnx"),
    ("ocr_det.onnx", "ocr_det.onnx"),
    ("ocr_rec_v6.onnx", "ocr_rec_v6.onnx"),
    ("ocr_rec_v6_dict.txt", "ocr_rec_v6_dict.txt"),
    ("encoder_fp16.onnx", "tableformer/encoder_fp16.onnx"),
    (
        "decoder_kv_layers.onnx",
        "tableformer/decoder_kv_layers.onnx",
    ),
    ("decoder_kv.onnx.data", "tableformer/decoder_kv.onnx.data"),
    ("bbox.onnx", "tableformer/bbox.onnx"),
    ("bbox.onnx.data", "tableformer/bbox.onnx.data"),
    ("MODELS_NOTICE.md", "MODELS_NOTICE.md"),
    ("models.json", "models.json"),
    ("LICENSE-Apache-2.0.txt", "LICENSE-Apache-2.0.txt"),
    ("LICENSE-BSD-3-Clause.txt", "LICENSE-BSD-3-Clause.txt"),
    (
        "LICENSE-CDLA-Permissive-2.0.txt",
        "LICENSE-CDLA-Permissive-2.0.txt",
    ),
    ("LICENSE-MIT.txt", "LICENSE-MIT.txt"),
    ("LICENSE-pdfium-binaries.txt", "LICENSE-pdfium-binaries.txt"),
];

/// The folder for the docling models: [`DOCLING_MODELS_ENV`], else `docler-rs/docling-models` in
/// the user's cache (`$XDG_CACHE_HOME`, `%LOCALAPPDATA%` or `~/.cache`).
///
/// docling.rs itself only knows the variable (and `.models` in the working directory or next to
/// the program), so a program that uses the default has to set it before it converts anything.
/// The `docler-rs` command and the Python package do that.
#[must_use]
pub fn docling_models_dir() -> PathBuf {
    let var = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(dir) = var(DOCLING_MODELS_ENV) {
        return dir.into();
    }
    let cache = var("XDG_CACHE_HOME")
        .or_else(|| var("LOCALAPPDATA").filter(|_| cfg!(windows)))
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".cache")))
        .unwrap_or_default();
    cache.join("docler-rs").join("docling-models")
}

/// Download the models of the [`Docling`](crate::Docling) converter to `dir` (about 480 MB).
///
/// Files that are there already stay, after a check of their content. `on_file` gets the name of
/// each file before its download.
pub async fn download_docling_models(dir: &Path, mut on_file: impl FnMut(&str)) -> Result<()> {
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(http_error)?;
    let sums = get(&client, "SHA256SUMS").await?;
    let sums = sums.bytes().await.map_err(http_error)?;
    check("SHA256SUMS", &hex(&Sha256::digest(&sums)), SUMS_SHA256)?;
    let sums = String::from_utf8_lossy(&sums);

    for (asset, rel) in FILES {
        let expected = checksum_of(&sums, asset)
            .ok_or_else(|| download_error(format!("{asset} is not in SHA256SUMS")))?;
        let path = dir.join(rel);
        if file_sha256(path.clone()).await?.as_deref() == Some(expected) {
            continue;
        }
        on_file(asset);
        let response = get(&client, asset).await?;
        save(response, &path, asset, expected).await?;
    }
    Ok(())
}

/// Write `response` to `path`, which only appears once it is complete and has the checksum.
async fn save(mut response: Response, path: &Path, asset: &str, expected: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let part = PartFile::new(path);
    let mut file = tokio::fs::File::create(&part.0).await?;
    let mut hasher = Sha256::new();
    while let Some(chunk) = response.chunk().await.map_err(http_error)? {
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    drop(file);
    check(asset, &hex(&hasher.finalize()), expected)?;
    tokio::fs::rename(&part.0, path).await?;
    Ok(())
}

/// The name of an unfinished file. Dropping it removes the file, also when a download is cancelled.
struct PartFile(PathBuf);

impl PartFile {
    /// A name of its own: two downloads at once must not write to the same file.
    fn new(path: &Path) -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        Self(path.with_added_extension(format!("{}-{count}.part", std::process::id())))
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        // Gone already if the download was complete.
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn get(client: &Client, asset: &str) -> Result<Response> {
    let response = client.get(format!("{RELEASE}/{asset}")).send().await;
    response
        .and_then(Response::error_for_status)
        .map_err(http_error)
}

/// SHA-256 of a file, `None` if there is none.
async fn file_sha256(path: PathBuf) -> Result<Option<String>> {
    tokio::task::spawn_blocking(move || {
        let mut file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let mut hasher = Sha256::new();
        let mut buffer = vec![0; 1 << 20];
        loop {
            match std::io::Read::read(&mut file, &mut buffer)? {
                0 => return Ok(Some(hex(&hasher.finalize()))),
                n => hasher.update(&buffer[..n]),
            }
        }
    })
    .await
    .map_err(|e| download_error(format!("checking a file failed: {e}")))?
}

/// The checksum of `asset` in `sha256sum`'s format: `<hex>  <name>` lines.
fn checksum_of<'a>(sums: &'a str, asset: &str) -> Option<&'a str> {
    sums.lines()
        .filter_map(|line| line.split_once("  "))
        .find(|(_, name)| *name == asset)
        .map(|(checksum, _)| checksum)
}

fn check(asset: &str, actual: &str, expected: &str) -> Result<()> {
    if actual == expected {
        return Ok(());
    }
    Err(download_error(format!(
        "{asset} has the wrong checksum ({actual}, expected {expected})"
    )))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn http_error(err: reqwest::Error) -> Error {
    Error::Http {
        converter: "docling".to_owned(),
        status: err.status().map(|status| status.as_u16()),
        message: format!("downloading the models: {err}"),
        retryable: err.is_timeout() || err.is_connect(),
    }
}

fn download_error(message: String) -> Error {
    Error::Backend {
        converter: "docling".to_owned(),
        message: format!("downloading the models: {message}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_checksum_of_the_exact_name() {
        let sums = "aa  decoder_kv.onnx.data\nbb  decoder_kv.onnx\n";
        assert_eq!(checksum_of(sums, "decoder_kv.onnx"), Some("bb"));
        assert_eq!(checksum_of(sums, "decoder.onnx"), None);
        assert!(check("x", "bb", "bb").is_ok());
        assert!(check("x", "bb", "bc").is_err());
    }

    #[test]
    fn the_release_is_the_one_of_the_checksum() {
        assert!(RELEASE.ends_with(&format!("/models-v1-{}", &SUMS_SHA256[..12])));
    }

    #[test]
    fn unfinished_files_have_their_own_names_and_go_away() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.onnx");
        let (one, two) = (PartFile::new(&path), PartFile::new(&path));
        assert_ne!(one.0, two.0);
        std::fs::write(&one.0, "half").unwrap();
        drop(one);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn hashes_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abc");
        assert_eq!(file_sha256(path.clone()).await.unwrap(), None);
        std::fs::write(&path, "abc").unwrap();
        assert_eq!(
            file_sha256(path).await.unwrap().as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
    }
}
