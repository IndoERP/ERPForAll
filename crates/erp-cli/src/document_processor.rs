// SPDX-License-Identifier: MIT OR Apache-2.0
//! The document worker gets private input files and writes into a per-invocation directory.
use erp_sdk::documents_worker::{Operation, Output, Processor};
use erp_sdk::{BoxFuture, Error, Result};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::AsyncReadExt;

pub(crate) struct LocalProcessor {
    pub executable: PathBuf,
    pub timeout: std::time::Duration,
}
const MAX_INPUT: usize = 64 * 1024 * 1024;
const MAX_FILES: usize = 128;
const MAX_RESULT: usize = 8 * 1024 * 1024;

fn io_error(_: std::io::Error) -> Error {
    Error::internal("Could not exchange files with the document worker.")
}
async fn input(dir: &Path, index: usize, bytes: &[u8]) -> Result<PathBuf> {
    if bytes.is_empty() || bytes.len() > MAX_INPUT {
        return Err(Error::validation(
            "A document worker input must be between 1 byte and 64 MiB.",
        ));
    }
    let path = dir.join(format!("input-{index}"));
    tokio::fs::write(&path, bytes).await.map_err(io_error)?;
    Ok(path)
}
async fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let meta = tokio::fs::symlink_metadata(path).await.map_err(io_error)?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(Error::validation(
            "The document worker output exceeds its limit or is not a file.",
        ));
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    tokio::fs::File::open(path)
        .await
        .map_err(io_error)?
        .take(limit as u64 + 1)
        .read_to_end(&mut buf)
        .await
        .map_err(io_error)?;
    if buf.len() > limit {
        return Err(Error::validation(
            "The document worker output exceeds its limit.",
        ));
    }
    Ok(buf)
}
impl Processor for LocalProcessor {
    fn execute(&self, operation: Operation) -> BoxFuture<'_, Result<Output>> {
        Box::pin(async move {
            static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
            let _permit = WORKERS
                .acquire()
                .await
                .map_err(|_| Error::internal("Document processor unavailable."))?;
            let directory = tempfile::tempdir().map_err(io_error)?;
            let dir = directory.path();
            let is_text = matches!(&operation, Operation::Extract { .. });
            let request = match operation {
                Operation::Extract {
                    bytes,
                    mimetype,
                    structured,
                } => json!({
                    "operation":"extract_text","media_type":mimetype,"input":input(dir,1,&bytes).await?,
                    "engine":if structured {"unlimited-ocr-2"} else {"pp-ocrv6-small"}
                }),
                Operation::Merge { inputs } => {
                    if inputs.is_empty()
                        || inputs.len() > MAX_FILES
                        || inputs
                            .iter()
                            .try_fold(0usize, |sum, x| sum.checked_add(x.len()))
                            .is_none_or(|sum| sum > MAX_INPUT)
                    {
                        return Err(Error::validation(
                            "PDF merge exceeds the document worker input limit.",
                        ));
                    }
                    let mut paths = Vec::with_capacity(inputs.len());
                    for (i, bytes) in inputs.iter().enumerate() {
                        paths.push(input(dir, i, bytes).await?);
                    }
                    json!({"operation":"merge","inputs":paths})
                }
                Operation::Split { bytes, groups } => {
                    json!({"operation":"split","input":input(dir,1,&bytes).await?,"groups":groups})
                }
                Operation::Rotate {
                    bytes,
                    pages,
                    degrees,
                } => {
                    json!({"operation":"rotate","input":input(dir,1,&bytes).await?,"pages":pages,"degrees":degrees})
                }
            };
            let job = dir.join("request.json");
            let result = dir.join("result.json");
            tokio::fs::write(&job, request.to_string())
                .await
                .map_err(io_error)?;
            let mut command = tokio::process::Command::new(&self.executable);
            command.env_clear();
            for key in [
                "HOME",
                "TMPDIR",
                "PATH",
                "ERP_DOCUMENTS_PPOCR_MODEL_DIR",
                "ERP_DOCUMENTS_UNLIMITED_MODEL_DIR",
                "ERP_DOCUMENTS_UNLIMITED_DEVICE",
            ] {
                if let Some(value) = std::env::var_os(key) {
                    command.env(key, value);
                }
            }
            let mut child = command
                .arg(job)
                .arg(&result)
                .current_dir(dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|_| Error::user("Cannot start the configured document worker."))?;
            let status = tokio::time::timeout(self.timeout, child.wait())
                .await
                .map_err(|_| Error::user("Document processing exceeded its time limit."))?
                .map_err(io_error)?;
            if !status.success() {
                return Err(Error::user(
                    "Document processing failed. Check the file format and the installed worker models.",
                ));
            }
            let raw: serde_json::Value =
                serde_json::from_slice(&read_bounded(&result, MAX_RESULT).await?)
                    .map_err(|_| Error::internal("Invalid document worker response."))?;
            if is_text {
                let text = raw["text"]
                    .as_str()
                    .ok_or_else(|| Error::internal("Missing document text."))?;
                if !raw["pages"].is_array() {
                    return Err(Error::internal("Missing document pages."));
                }
                return Ok(Output::Text {
                    text: text.to_owned(),
                    pages: raw["pages"].clone(),
                });
            }
            let names = raw["outputs"]
                .as_array()
                .filter(|v| !v.is_empty() && v.len() <= MAX_FILES)
                .ok_or_else(|| Error::internal("Invalid document output list."))?;
            let mut files = Vec::with_capacity(names.len());
            let mut remaining = MAX_INPUT;
            for (index, name) in names.iter().enumerate() {
                let expected = format!("output-{}.pdf", index + 1);
                if name.as_str() != Some(expected.as_str()) {
                    return Err(Error::internal("Unexpected document output name."));
                }
                let bytes = read_bounded(&dir.join(expected), remaining).await?;
                remaining -= bytes.len();
                files.push(bytes);
            }
            Ok(Output::Files(files))
        })
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "isolated worker protocol assertions")]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn worker_stops_at_the_configured_deadline() {
        let dir = tempfile::tempdir().expect("test directory");
        let executable = dir.path().join("worker");
        tokio::fs::write(&executable, "#!/bin/sh\nexec /bin/sleep 10\n")
            .await
            .expect("write worker");
        tokio::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700))
            .await
            .expect("make worker executable");
        let worker = LocalProcessor {
            executable,
            timeout: std::time::Duration::from_millis(50),
        };
        let output = worker
            .execute(Operation::Split {
                bytes: b"%PDF-input".to_vec(),
                groups: vec![],
            })
            .await;
        assert!(
            matches!(output, Err(error) if error.to_string().contains("exceeded its time limit"))
        );
    }

    #[tokio::test]
    async fn worker_outputs_stay_inside_the_private_directory_and_failures_are_reported() {
        let dir = tempfile::tempdir().expect("test directory");
        let executable = dir.path().join("worker");
        async fn run(path: &Path, response: &str, code: i32) -> Result<Output> {
            let contents = format!(
                "#!/bin/sh\nprintf '%s' '{}' > \"$2\"\nexit {code}\n",
                response
            );
            tokio::fs::write(path, contents)
                .await
                .expect("write test worker");
            tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
                .await
                .expect("make worker executable");
            LocalProcessor {
                executable: path.to_owned(),
                timeout: std::time::Duration::from_secs(30),
            }
            .execute(Operation::Split {
                bytes: b"%PDF-fixture".to_vec(),
                groups: vec![],
            })
            .await
        }
        assert!(
            run(&executable, r#"{"outputs":["../outside.pdf"]}"#, 0)
                .await
                .is_err()
        );
        assert!(
            run(&executable, r#"{"outputs":["output-1.pdf"]}"#, 2)
                .await
                .is_err()
        );
        let script = r#"#!/bin/sh
printf '%s' '%PDF-result' > output-1.pdf
printf '%s' '{"outputs":["output-1.pdf"]}' > "$2"
"#;
        tokio::fs::write(&executable, script)
            .await
            .expect("replace worker");
        let files = LocalProcessor {
            executable,
            timeout: std::time::Duration::from_secs(30),
        }
        .execute(Operation::Split {
            bytes: b"%PDF-input".to_vec(),
            groups: vec![],
        })
        .await
        .expect("completed job");
        assert!(matches!(files,Output::Files(files) if files==[b"%PDF-result".to_vec()]));
    }
}
