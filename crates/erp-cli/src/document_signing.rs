// SPDX-License-Identifier: MIT OR Apache-2.0
//! Compose the Sign addon with the operator's isolated organization-seal worker.
use crate::{CliError, Result};
use erp_addon_sign::{Mark, SealedPdf, Sealer, SignRuntime};
use erp_sdk::{BoxFuture, Error};
use erp_server::config::SignFiles;

struct OrganizationSealer(erp_sign_worker::Client);

impl Sealer for OrganizationSealer {
    fn profile(&self, company: i64) -> erp_sdk::Result<String> {
        self.0
            .profile(company)
            .map_err(|error| Error::user(error.to_string()))
    }

    fn validate<'a>(
        &'a self,
        pdf: Vec<u8>,
        fields: Vec<erp_addon_sign::Placement>,
    ) -> BoxFuture<'a, erp_sdk::Result<()>> {
        Box::pin(async move {
            let fields = serde_json::to_value(fields)
                .and_then(serde_json::from_value)
                .map_err(|_| {
                    Error::invariant("The Sign addon and its worker disagree on PDF fields.")
                })?;
            self.0
                .validate(pdf, fields)
                .await
                .map_err(|error| Error::validation(error.to_string()))
        })
    }

    fn seal<'a>(
        &'a self,
        company: i64,
        profile: &'a str,
        pdf: Vec<u8>,
        marks: Vec<Mark>,
    ) -> BoxFuture<'a, erp_sdk::Result<SealedPdf>> {
        Box::pin(async move {
            let marks = serde_json::to_value(marks)
                .and_then(serde_json::from_value)
                .map_err(|_| {
                    Error::invariant("The Sign addon and its worker disagree on PDF fields.")
                })?;
            let sealed = self
                .0
                .seal(company, profile, pdf, marks)
                .await
                .map_err(|error| Error::user(error.to_string()))?;
            Ok(SealedPdf {
                bytes: sealed.bytes,
                certificate_sha256: sealed.certificate_sha256,
            })
        })
    }
}

pub(crate) fn runtime(files: &SignFiles, origin: &str) -> Result<SignRuntime> {
    let worker = erp_sign_worker::Client::new(files.worker.clone(), files.profiles.clone())
        .map_err(|error| CliError::Execution(error.to_string()))?;
    SignRuntime::new(
        origin.into(),
        *files.invitation_key(),
        std::sync::Arc::new(OrganizationSealer(worker)),
    )
    .map_err(Into::into)
}
