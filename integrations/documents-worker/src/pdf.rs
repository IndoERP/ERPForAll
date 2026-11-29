// SPDX-License-Identifier: MIT OR Apache-2.0
use std::{io::Write, ops::RangeInclusive, path::Path};

use anyhow::{Context, Result, ensure};
use erp_pdf::{AnnotationPolicy, Limit, OutlinePolicy, PageSelection, PdfLimits, ReadingCopy};
use lopdf::Document;

use crate::{Outputs, read_bounded};

// Bound the aggregate size of source files held in memory during a merge.
const MAX_MERGE_BYTES: usize = 256 * 1024 * 1024;

pub fn load(bytes: &[u8], limits: &PdfLimits) -> Result<Document> {
    let doc = Document::load_mem_with_options(
        bytes,
        lopdf::LoadOptions {
            strict: true,
            max_decompressed_size: Some(limits.get(Limit::DecodedBytes)),
            ..Default::default()
        },
    )
    .context("load PDF")?;
    ensure!(
        !doc.trailer.has(b"Encrypt") && !doc.is_encrypted() && !doc.was_encrypted(),
        "encrypted PDF files are unsupported"
    );
    ensure!(
        doc.objects.len() <= limits.get(Limit::Objects),
        "PDF exceeds the object limit"
    );
    Ok(doc)
}

fn page_count(bytes: &[u8], limits: &PdfLimits) -> Result<u32> {
    let count = load(bytes, limits)?
        .page_iter()
        .take(limits.get(Limit::Pages) + 1)
        .count();
    ensure!(count > 0, "PDF has no pages");
    ensure!(
        count <= limits.get(Limit::Pages),
        "PDF exceeds the page limit"
    );
    Ok(u32::try_from(count)?)
}

fn reading_copy() -> ReadingCopy {
    ReadingCopy::new()
        .annotations(AnnotationPolicy::KeepSelfContained)
        .outlines(OutlinePolicy::Keep)
}

pub fn merge(inputs: &[impl AsRef<Path>], outputs: &mut Outputs<'_>) -> Result<Vec<String>> {
    let limits = PdfLimits::default();
    ensure!(
        (2..=limits.get(Limit::Documents)).contains(&inputs.len()),
        "PDF merge requires between 2 and {} files",
        limits.get(Limit::Documents)
    );
    let mut remaining = MAX_MERGE_BYTES;
    let mut documents = Vec::with_capacity(inputs.len());
    for (index, input) in inputs.iter().enumerate() {
        let limit = remaining.min(limits.get(Limit::InputBytes));
        let bytes = read_bounded(input.as_ref(), limit)
            .with_context(|| format!("read PDF merge input {}", index + 1))?;
        remaining -= bytes.len();
        documents.push(bytes);
    }
    let mut file = outputs.stage()?;
    reading_copy().merge(documents, &limits, &mut |bytes| file.write_all(bytes))?;
    Ok(vec![outputs.publish(file)?])
}

fn split_ranges(
    groups: Option<Vec<Vec<u32>>>,
    pages: u32,
    limits: &PdfLimits,
) -> Result<Vec<RangeInclusive<u32>>> {
    let groups = groups
        .filter(|groups| !groups.is_empty())
        .unwrap_or_else(|| (1..=pages).map(|page| vec![page]).collect());
    ensure!(
        groups.len() <= limits.get(Limit::Documents),
        "PDF split exceeds the output document limit"
    );
    let mut next = 1;
    let mut ranges = Vec::with_capacity(groups.len());
    for group in groups {
        let first = next;
        ensure!(!group.is_empty(), "PDF split groups must contain pages");
        for page in group {
            ensure!(
                page == next && page <= pages,
                "PDF split groups must partition all pages consecutively"
            );
            next += 1;
        }
        ranges.push(first..=next - 1);
    }
    ensure!(
        next == pages + 1,
        "PDF split groups must partition all pages consecutively"
    );
    Ok(ranges)
}

pub fn split(
    input: &Path,
    groups: Option<Vec<Vec<u32>>>,
    outputs: &mut Outputs<'_>,
) -> Result<Vec<String>> {
    let limits = PdfLimits::default();
    let bytes = read_bounded(input, limits.get(Limit::InputBytes)).context("read PDF to split")?;
    let ranges = split_ranges(groups, page_count(&bytes, &limits)?, &limits)?;
    let mut names = Vec::new();
    reading_copy().split(&bytes, &ranges, &limits, &mut |pdf| {
        let name = outputs.publish_bytes(pdf).map_err(std::io::Error::other)?;
        names.push(name);
        Ok(())
    })?;
    Ok(names)
}

pub fn rotate(
    input: &Path,
    pages: Vec<u32>,
    degrees: i32,
    outputs: &mut Outputs<'_>,
) -> Result<Vec<String>> {
    ensure!(
        matches!(degrees, 90 | 180 | 270),
        "PDF rotation must be 90, 180 or 270 degrees clockwise"
    );
    let limits = PdfLimits::default();
    let bytes = read_bounded(input, limits.get(Limit::InputBytes)).context("read PDF to rotate")?;
    let pages = if pages.is_empty() {
        (1..=page_count(&bytes, &limits)?).collect()
    } else {
        pages
    };
    let selection = PageSelection::new(pages, &limits)?;
    let rotation = erp_pdf::Rotation::new(degrees)?;
    let mut file = outputs.stage()?;
    erp_pdf::rotate(&bytes, &selection, rotation, &limits, &mut |bytes| {
        file.write_all(bytes)
    })?;
    Ok(vec![outputs.publish(file)?])
}
