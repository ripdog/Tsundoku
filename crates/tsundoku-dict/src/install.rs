//! Downloading a dictionary's data and building the file from it.

use crate::store::Writer;
use crate::{DictError, Language, japanese};
use futures::StreamExt;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

/// How far [`install`] has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Progress {
    /// Downloading the data.
    Downloading {
        /// Bytes received.
        received: u64,
        /// Bytes in all, if the server says.
        total: Option<u64>,
    },
    /// Building the dictionary from it.
    Building,
}

/// Downloads the data at `url` (normally [`Language::source_url`]) and builds the
/// dictionary at `path` from it, replacing the one there only once it is complete.
pub async fn install(
    language: Language,
    url: &str,
    path: &Path,
    mut on_progress: impl FnMut(Progress),
) -> Result<(), DictError> {
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let data = path.with_extension("download");
    let built = path.with_extension("building");
    let result = async {
        download(url, &data, &mut on_progress).await?;
        on_progress(Progress::Building);
        let (from, to) = (data.clone(), built.clone());
        tokio::task::spawn_blocking(move || build(language, &from, &to))
            .await
            .map_err(|error| DictError::BadData(error.to_string()))??;
        Ok(tokio::fs::rename(&built, path).await?)
    }
    .await;
    for leftover in [data, built] {
        let _ = tokio::fs::remove_file(leftover).await;
    }
    result
}

async fn download(
    url: &str,
    to: &PathBuf,
    on_progress: &mut impl FnMut(Progress),
) -> Result<(), DictError> {
    const REPORT_EVERY: u64 = 256 * 1024;
    let client = reqwest::Client::builder()
        .user_agent(concat!("tsundoku/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(20))
        .read_timeout(std::time::Duration::from_secs(60))
        .build()?;
    let response = client.get(url).send().await?.error_for_status()?;
    let total = response.content_length();
    let mut file = tokio::fs::File::create(to).await?;
    let mut received = 0;
    let mut reported = 0;
    on_progress(Progress::Downloading { received, total });
    let mut body = response.bytes_stream();
    while let Some(bytes) = body.next().await {
        let bytes = bytes?;
        file.write_all(&bytes).await?;
        received += bytes.len() as u64;
        if received - reported >= REPORT_EVERY {
            reported = received;
            on_progress(Progress::Downloading { received, total });
        }
    }
    file.flush().await?;
    Ok(())
}

/// Builds the dictionary file `to` from downloaded data.
fn build(language: Language, from: &Path, to: &Path) -> Result<(), DictError> {
    let mut writer = Writer::create(to)?;
    let input = open(from)?;
    match language {
        Language::Japanese => {
            let date = japanese::jmdict::import(input, &mut writer)?;
            writer.finish("JMdict", date.as_deref())
        }
    }
}

/// Reads a file, unpacking it if it is gzipped: a server may have labelled the
/// download so that it was unpacked on the way.
fn open(path: &Path) -> Result<Box<dyn BufRead>, DictError> {
    const CAPACITY: usize = 1 << 20;
    let mut input = BufReader::with_capacity(CAPACITY, std::fs::File::open(path)?);
    Ok(if input.fill_buf()?.starts_with(&[0x1f, 0x8b]) {
        let unpacked: Box<dyn Read> = Box::new(flate2::bufread::GzDecoder::new(input));
        Box::new(BufReader::with_capacity(CAPACITY, unpacked))
    } else {
        Box::new(input)
    })
}
