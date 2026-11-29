// SPDX-License-Identifier: MIT OR Apache-2.0
use std::{
    env,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

mod ocr;
mod pdf;
#[cfg(test)]
mod tests;

const MAX_REQUEST_BYTES: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    ExtractText {
        input: PathBuf,
        media_type: String,
        engine: ocr::EngineKind,
    },
    Merge {
        inputs: Vec<PathBuf>,
    },
    Split {
        input: PathBuf,
        groups: Option<Vec<Vec<u32>>>,
    },
    Rotate {
        input: PathBuf,
        #[serde(default)]
        pages: Vec<u32>,
        degrees: i32,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
enum Response {
    ExtractText(ocr::ExtractedText),
    Pdf { outputs: Vec<String> },
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let result = match args.as_slice() {
        [request, result] => run(Path::new(request), Path::new(result)),
        _ => {
            eprintln!("Usage: erp-documents-worker <request.json> <result.json>");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Documents worker: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(request_path: &Path, result_path: &Path) -> Result<()> {
    let request = read_bounded(request_path, MAX_REQUEST_BYTES).context("read worker request")?;
    let request: Request = serde_json::from_slice(&request).context("decode worker request")?;
    let directory = result_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut outputs = Outputs::new(directory);
    let response = match request {
        Request::ExtractText {
            input,
            media_type,
            engine,
        } => Response::ExtractText(ocr::extract(&input, &media_type, engine)?),
        Request::Merge { inputs } => Response::Pdf {
            outputs: pdf::merge(&inputs, &mut outputs)?,
        },
        Request::Split { input, groups } => Response::Pdf {
            outputs: pdf::split(&input, groups, &mut outputs)?,
        },
        Request::Rotate {
            input,
            pages,
            degrees,
        } => Response::Pdf {
            outputs: pdf::rotate(&input, pages, degrees, &mut outputs)?,
        },
    };
    let mut result = outputs.stage()?;
    serde_json::to_writer(&mut result, &response).context("write worker result")?;
    // The result is the commit marker. A failed request must never publish it.
    result
        .persist_noclobber(result_path)
        .context("publish worker result")?;
    outputs.commit();
    Ok(())
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "worker input must be a regular file");
    ensure!(
        metadata.len() <= limit as u64,
        "worker input exceeds the {limit}-byte limit"
    );
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("read {}", path.display()))?;
    ensure!(
        bytes.len() <= limit,
        "worker input exceeds the {limit}-byte limit"
    );
    Ok(bytes)
}

struct Outputs<'a> {
    directory: &'a Path,
    published: Vec<PathBuf>,
}

impl<'a> Outputs<'a> {
    fn new(directory: &'a Path) -> Self {
        Self {
            directory,
            published: Vec::new(),
        }
    }

    fn stage(&self) -> Result<NamedTempFile> {
        NamedTempFile::new_in(self.directory).context("stage worker output")
    }

    fn publish(&mut self, file: NamedTempFile) -> Result<String> {
        let name = format!("output-{}.pdf", self.published.len() + 1);
        let path = self.directory.join(&name);
        file.persist_noclobber(&path)
            .context("publish worker PDF")?;
        self.published.push(path);
        Ok(name)
    }

    fn publish_bytes(&mut self, bytes: &[u8]) -> Result<String> {
        let mut file = self.stage()?;
        file.write_all(bytes).context("write worker PDF")?;
        self.publish(file)
    }

    fn commit(&mut self) {
        self.published.clear();
    }
}

impl Drop for Outputs<'_> {
    fn drop(&mut self) {
        for path in &self.published {
            if let Err(error) = fs::remove_file(path) {
                eprintln!("Documents worker: remove failed PDF output: {error}");
            }
        }
    }
}
